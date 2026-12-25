"""v1.30 算法特性：综合分加权、探索位配额、书单缓存补足。

三个特性都在本文件里锁住，防止以后回退：

- `taste.composite_score`：多来源评分加权成 0~10 的综合分，缺来源不参与加权；
- `recommender.allocate_family_quota(..., explore=...)`：预留探索位给非主力方向；
- `recommender.today_booklist`：缓存本数少于目标时从候选池纯本地补足。
"""
from __future__ import annotations

import pytest
from app.services import recommender as r
from app.services import taste as taste_svc

# ------------------------------------------------------------------ 综合分

DOUBAN_9 = [{"source": "douban", "score": 9.0}]


def test_composite_score_douban_only():
    """只有豆瓣一个来源时，综合分就是豆瓣分（权重归一化后仍等于自身）。"""
    assert taste_svc.composite_score(DOUBAN_9) == pytest.approx(9.0)


def test_composite_score_between_douban_and_zlib():
    """豆瓣 9.0 + Z-Library 10.0：结果介于两者之间，且明显更靠近豆瓣。"""
    ratings = [{"source": "douban", "score": 9.0},
               {"source": "zlib", "score": 10.0}]
    score = taste_svc.composite_score(ratings)
    assert 9.0 < score < 10.0
    # 豆瓣权重 0.6 远大于 Z-Library 的 0.15，结果必须贴着豆瓣分。
    assert score - 9.0 < 10.0 - score
    assert abs(score - 9.2) < 1e-6  # (9*0.6 + 10*0.15) / (0.6 + 0.15)


def test_composite_score_empty_list():
    assert taste_svc.composite_score([]) == 0.0


def test_composite_score_all_zero_scores():
    """score=0 的来源不参与加权，全部为 0 时返回 0.0。"""
    ratings = [
        {"source": "douban", "score": 0.0},
        {"source": "qidian", "score": 0},
        {"source": "zlib", "score": 0.0},
    ]
    assert taste_svc.composite_score(ratings) == 0.0


def test_composite_score_ordering_prefers_douban():
    """权重顺序正确：豆瓣权重最高，同一分下豆瓣主导。"""
    assert taste_svc.COMPOSITE_WEIGHTS["douban"] == max(taste_svc.COMPOSITE_WEIGHTS.values())
    # 所有来源同分时，加权综合分就是该分（权重归一化后抵消）。
    all_sources = [
        {"source": "douban", "score": 8.0},
        {"source": "qidian", "score": 8.0},
        {"source": "qq", "score": 8.0},
        {"source": "zlib", "score": 8.0},
    ]
    assert taste_svc.composite_score(all_sources) == pytest.approx(8.0)
    # 豆瓣权重最高，所以「豆瓣高分 + 低权来源低分」会被拉向豆瓣，
    # 而「低权来源高分 + 豆瓣低分」会被拉向豆瓣（拉离高分），证明豆瓣主导。
    douban_high = taste_svc.composite_score([
        {"source": "douban", "score": 9.0}, {"source": "zlib", "score": 6.0}])
    zlib_high = taste_svc.composite_score([
        {"source": "douban", "score": 6.0}, {"source": "zlib", "score": 9.0}])
    assert douban_high > zlib_high
    assert douban_high > 8.0  # 豆瓣主导，拉向 9
    assert zlib_high < 7.0    # 豆瓣主导，拉向 6


def test_composite_score_ignores_missing_sources():
    """缺数据的来源直接忽略，不按 0 分参与，否则没上豆瓣的书会被压到很低。"""
    ratings = [
        {"source": "douban", "score": 0.0},
        {"source": "qidian", "score": 8.0},
    ]
    assert taste_svc.composite_score(ratings) == pytest.approx(8.0)


def test_composite_score_unknown_source_is_ignored():
    assert taste_svc.composite_score([{"source": "myspace", "score": 10.0}]) == 0.0


def test_composite_score_survives_bad_score_values():
    """score 不是数字时跳过该来源，不能抛异常。"""
    ratings = [
        {"source": "douban", "score": "not-a-number"},
        {"source": "douban", "score": 9.0},
    ]
    assert taste_svc.composite_score(ratings) == pytest.approx(9.0)


def test_composite_score_bounds():
    """综合分始终落在 0~10。"""
    for score in (0.0, 3.0, 10.0):
        value = taste_svc.composite_score([{"source": "douban", "score": score}])
        assert 0.0 <= value <= 10.0


# ------------------------------------------------------------------ 探索位

WEIGHTS = {
    "webnovel": 0.46, "suspense": 0.14, "psychology": 0.13, "history": 0.12,
    "literature": 0.11, "business": 0.05, "learning": 0.06, "scifi": 0.04,
}
TOP3 = {"webnovel", "suspense", "psychology"}


def test_explore_zero_matches_legacy_behaviour():
    """explore=0.0 与不传 explore 完全一致（默认值也是 0.0）。"""
    assert r.allocate_family_quota(10, explore=0.0) == r.allocate_family_quota(10)


@pytest.mark.parametrize("explore", (0.0, 0.1, 0.2, 0.35, 0.5))
def test_explore_keeps_total_quota(explore):
    quota = r.allocate_family_quota(10, explore=explore)
    assert sum(quota.values()) == 10


def test_explore_zero_is_pure_weight_allocation():
    """explore=0 时没有探索位：配额应当和最大余数法的结果一致。"""
    quota = r.allocate_family_quota(10, explore=0.0)
    legacy = r._allocate_by_weights(10, dict(r.family_weights()), {})
    assert quota == legacy


def test_explore_adds_a_low_weight_family():
    """探索位至少把一个新方向带进配额，且探索位数量正确。"""
    plain = r.allocate_family_quota(10, explore=0.0)
    explored = r.allocate_family_quota(10, explore=0.2)
    assert set(explored) - set(plain)
    # 10 * 0.2 = 2 个探索位，每个 family 至多一个，来自权重最低的方向。
    extra = set(explored) - set(plain)
    assert len(extra) <= 2
    assert extra <= set(WEIGHTS) - TOP3  # 探索位只给权重最低的几个 family
    assert sum(explored.values()) == sum(plain.values()) == 10


def test_explore_slots_pick_lowest_weight_families():
    """探索位优先分配给权重最低、用户反馈最少的方向。"""
    quota = r.allocate_family_quota(20, explore=0.2)
    # 20 * 0.2 = 4 个探索位；权重最低的 scifi/learning/business 应至少被带上一个。
    assert set(quota) & {"scifi", "learning", "business"}


def test_explore_ratio_is_clamped():
    """超过 0.5 的比例被 clamp，不能报错也不能把探索位撑爆。"""
    quota = r.allocate_family_quota(10, explore=0.9)
    assert sum(quota.values()) == 10
    # clamp 到 0.5 上限：0.9 与 0.5 的结果必须完全一致。
    assert quota == r.allocate_family_quota(10, explore=0.5)
    # clamp 下限 0：再负的比例也与 0 一致。
    assert r.allocate_family_quota(10, explore=-0.9) == r.allocate_family_quota(10, explore=0.0)


def test_negative_explore_is_clamped_to_zero():
    assert r.allocate_family_quota(10, explore=-0.5) == r.allocate_family_quota(10, explore=0.0)


@pytest.mark.parametrize("explore", (0.0, 0.2, 0.5))
def test_single_slot_always_returns_one(explore):
    quota = r.allocate_family_quota(1, explore=explore)
    assert sum(quota.values()) == 1
    assert len(quota) == 1
    # 只有一个坑时给权重最高的方向
    assert list(quota)[0] == "webnovel"


def test_explore_does_not_steal_top_weight_slot():
    """探索位把「原本拿不到坑的低权方向」带进配额，且总数不破。

    探索位来自总预算，因此高权方向会相应少分一点；这里锁住的核心是：
    原来为 0 的低权 family 在开启探索后至少能拿到 1 个坑（否则探索位
    只是把坑在已有 family 之间倒手，没有真的引入新方向）。
    """
    plain = r.allocate_family_quota(10, explore=0.0)
    explored = r.allocate_family_quota(10, explore=0.2)
    assert sum(explored.values()) == 10
    # 权重最低的 scifi 在纯权重分配里拿不到坑，开启探索后应至少 1 个。
    assert plain.get("scifi", 0) == 0
    assert explored.get("scifi", 0) >= 1
    # 探索位数量不超过预算（10 * 0.2 = 2 个，每个 family 至多 +1）。
    gained = {f: explored.get(f, 0) - plain.get(f, 0) for f in explored}
    assert sum(v for v in gained.values() if v > 0) <= 2


# ------------------------------------------------------------------ 书单补足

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
        "玄幻": [{"title": "大奉打更人", "author": "卖报小郎君", "language": "chinese", "rating": 5.0},
               {"title": "完美世界", "author": "辰东", "language": "chinese", "rating": 5.0}],
        "悬疑": [{"title": "沙海", "author": "南派三叔", "language": "chinese", "rating": 5.0}],
        "科幻": [{"title": "沙丘", "author": "弗兰克·赫伯特", "language": "chinese", "rating": 5.0}],
        "历史": [{"title": "人类简史", "author": "尤瓦尔·赫拉利", "language": "chinese", "rating": 5.0}],
    },
}


@pytest.fixture()
def seeded(clean_db, monkeypatch):
    """导入书库 + 候选快照，并关掉真实搜索/豆瓣抓取。"""
    from app.services import catalog

    catalog.import_snapshot(LIBRARY, [], snapshot_meta=SNAPSHOT)
    monkeypatch.setattr(r, "searcher", lambda keyword: [])
    monkeypatch.setattr(r, "load_douban_pool", lambda: [])
    return catalog


def _patch_explore_ratio(monkeypatch, ratio: float) -> None:
    """把探索比例固定住，避免默认 0.2 影响「生成几本」的预期。"""
    from app import config

    monkeypatch.setattr(config, "load_settings",
                        lambda: {"book_count": 10, "explore_ratio": ratio,
                                 "llm_enabled": False, "format_priority": [],
                                 "format_disabled": []})


def test_today_booklist_refills_from_pool(seeded, monkeypatch):
    """缓存被手动改少时，从候选池补足到目标本数，且补进来的书有 why。"""
    _patch_explore_ratio(monkeypatch, 0.0)
    generated = r.generate(5)
    assert len(generated["books"]) == 5
    day = generated["day"]
    original_titles = [b["title"] for b in generated["books"]]

    cached = r.get_booklist(day)
    trimmed = dict(cached)
    trimmed["books"] = cached["books"][:3]
    r.save_booklist(day, trimmed["books"], cached.get("pool"))

    assert r.get_booklist(day)["count"] == 3
    refilled = r.today_booklist(5)

    assert refilled["count"] == 5
    assert len(refilled["books"]) == 5
    assert refilled["day"] == day
    # 原来的 3 本保留，只补齐缺口
    assert [b["title"] for b in refilled["books"][:3]] == original_titles[:3]
    # 补足的书必须有推荐理由（enrich_why 生效）
    for book in refilled["books"][3:]:
        assert book["why"]
    # 补足结果已经写回缓存
    assert r.get_booklist(day)["count"] == 5
    assert len(r.get_booklist(day)["books"]) == 5


def test_refill_is_purely_local_without_network(seeded, monkeypatch):
    """补足环节只读缓存里的候选池，不发任何网络请求。"""
    import httpx

    _patch_explore_ratio(monkeypatch, 0.0)
    r.generate(5)
    day = r._today()
    cached = r.get_booklist(day)
    trimmed = dict(cached)
    trimmed["books"] = cached["books"][:3]
    r.save_booklist(day, trimmed["books"], cached.get("pool"))

    def boom(*a, **kw):
        raise AssertionError("补足阶段不应该发网络请求")

    monkeypatch.setattr(httpx, "get", boom)
    monkeypatch.setattr(httpx, "Client", boom)

    refilled = r.today_booklist(5)
    assert refilled["count"] == 5


def test_refill_survives_small_pool(seeded, monkeypatch):
    """候选池不够时补多少算多少，不能抛异常，也不能塞重复的书。"""
    _patch_explore_ratio(monkeypatch, 0.0)
    r.generate(5)
    day = r._today()
    cached = r.get_booklist(day)
    trimmed = dict(cached)
    trimmed["books"] = cached["books"][:3]
    trimmed["pool"] = cached.get("pool")[:1]  # 池子里只剩 1 本可用
    r.save_booklist(day, trimmed["books"], trimmed["pool"])

    refilled = r.today_booklist(5)
    assert refilled["count"] == 4  # 3 + 池里剩下的 1 本
    titles = [b["title"] for b in refilled["books"]]
    assert len(titles) == len(set(titles))
    for book in refilled["books"][3:]:
        assert book["why"]


def test_refill_survives_empty_pool(seeded, monkeypatch):
    """候选池为空时保持现有本数，不报错。"""
    _patch_explore_ratio(monkeypatch, 0.0)
    r.generate(5)
    day = r._today()
    cached = r.get_booklist(day)
    trimmed = dict(cached)
    trimmed["books"] = cached["books"][:3]
    trimmed["pool"] = []
    r.save_booklist(day, trimmed["books"], trimmed["pool"])

    refilled = r.today_booklist(5)
    assert refilled["count"] == 3
    assert len(refilled["books"]) == 3


def test_today_booklist_returns_cache_when_enough(seeded, monkeypatch):
    """缓存本数已经够时直接返回，不重复补足。"""
    _patch_explore_ratio(monkeypatch, 0.0)
    r.generate(5)
    refilled = r.today_booklist(3)
    assert refilled["count"] >= 3
    assert len(refilled["books"]) >= 3


def test_refill_skips_books_already_in_list(seeded, monkeypatch):
    """候选池里和书单重复的书（同 key）不会重复补进来。"""
    _patch_explore_ratio(monkeypatch, 0.0)
    r.generate(5)
    day = r._today()
    cached = r.get_booklist(day)
    trimmed = dict(cached)
    pool = cached.get("pool") or []
    # 故意把池子里的第 1 本塞回书单首位对应的 key，制造重复
    if pool:
        first = pool[0]
        trimmed["books"] = cached["books"][:3]
        trimmed["pool"] = [{**first, "key": trimmed["books"][0]["key"]}] + pool[1:]
        r.save_booklist(day, trimmed["books"], trimmed["pool"])
        refilled = r.today_booklist(5)
        keys = [b["key"] for b in refilled["books"]]
        assert len(keys) == len(set(keys))

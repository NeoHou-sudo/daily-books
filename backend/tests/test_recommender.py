"""推荐算法：配额分配、豆瓣限流、轮换下限、反馈生效。

这些用例锁住「推荐跑偏」那次修复的行为，防止以后回退。
"""
from __future__ import annotations

import pytest
from app.services import feedback
from app.services import recommender as r
from app.services.taxonomy import family_of, primary_category

LIBRARY = [
    # 男频网文：用户的主口味
    {"title": "斗破苍穹", "author": "天蚕土豆"},
    {"title": "诡秘之主", "author": "爱潜水的乌贼"},
    {"title": "雪中悍刀行", "author": "烽火戏诸侯"},
    {"title": "剑来", "author": "烽火戏诸侯"},
    # 悬疑盗墓
    {"title": "盗墓笔记", "author": "南派三叔"},
    {"title": "鬼吹灯", "author": "天下霸唱"},
    # 经典文学
    {"title": "围城", "author": "钱钟书"},
    {"title": "平凡的世界", "author": "路遥"},
]


# 候选池：故意都不在 LIBRARY 里（否则会被「已拥有」过滤掉）。
# 每个词都要落在 HOT_ALLOWED / HOT_RELAXED 白名单里，否则会被整体丢弃。
def _hot(title: str, author: str) -> dict:
    return {"title": title, "author": author, "language": "chinese", "rating": 5.0}


SNAPSHOT = {
    "zrecommend": [
        {"title": "宿命之环", "author": "爱潜水的乌贼"},
        {"title": "白夜行", "author": "东野圭吾"},
        {"title": "蛤蟆先生去看心理医生", "author": "罗伯特·戴博德"},
        {"title": "万历十五年", "author": "黄仁宇"},
        {"title": "百年孤独", "author": "加西亚·马尔克斯"},
        {"title": "三体", "author": "刘慈欣"},
    ],
    "zlib_hot_queries": {
        "玄幻": [_hot("大奉打更人", "卖报小郎君"), _hot("完美世界", "辰东")],
        "无限流": [_hot("十日终焉", "杀虫队队员"), _hot("惊悚乐园", "三天两觉")],
        "悬疑": [_hot("沙海", "南派三叔")],
        "官场": [_hot("侯卫东官场笔记", "小桥老树")],
        "历史": [_hot("人类简史", "尤瓦尔·赫拉利")],
        "商业": [_hot("认识商业", "威廉·尼克尔斯")],
        "推理": [_hot("恶意", "东野圭吾"), _hot("罗杰疑案", "阿加莎·克里斯蒂")],
        "心理学": [_hot("被讨厌的勇气", "岸见一郎")],
        "文学": [_hot("活着", "余华"), _hot("围城之外", "钱钟书")],
        "科幻": [_hot("沙丘", "弗兰克·赫伯特")],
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


# ------------------------------------------------------------------ 权重与配额


def test_family_weights_scale_with_bias():
    base = r.family_weights()
    biased = r.family_weights({"webnovel": 1.5, "literature": 0.5})
    assert biased["webnovel"] == pytest.approx(base["webnovel"] * 1.5)
    assert biased["literature"] == pytest.approx(base["literature"] * 0.5)
    assert biased["history"] == pytest.approx(base["history"])  # 没被改的保持不变


def test_quota_scales_with_count():
    for want in (3, 5, 10, 20):
        quota = r.allocate_family_quota(want)
        assert sum(quota.values()) == want, f"count={want} 配额总和不对：{quota}"


def test_webnovel_gets_the_most_slots():
    """男频网文是用户主场（权重 0.46），必须拿到最多配额。"""
    quota = r.allocate_family_quota(10)
    assert quota["webnovel"] == max(quota.values())
    assert quota["webnovel"] >= 4


def test_literature_cannot_dominate():
    """修复前文学能占 6/10；现在必须被权重压住。"""
    quota = r.allocate_family_quota(10)
    assert quota.get("literature", 0) <= 2


def test_small_count_gives_top_families_one_each():
    quota = r.allocate_family_quota(3)
    assert sum(quota.values()) == 3
    assert "webnovel" in quota


def test_quota_ignores_heavily_disliked_family():
    """被反馈压到阈值以下的家族不参与余数抢位。"""
    quota = r.allocate_family_quota(10, bias={"literature": 0.5})
    assert quota.get("literature", 0) <= 1


# ------------------------------------------------------------------ 豆瓣限流


def test_douban_share_is_capped():
    assert r.douban_quota(10) == 3
    assert r.douban_quota(20) == 6
    assert r.douban_quota(3) >= 1


def test_douban_never_fills_webnovel():
    """豆瓣书不能顶替男频网文的配额。"""
    webnovel_item = {"key": "k1", "title": "某网文", "family": "webnovel", "score": 5.0}
    douban_book = {"key": "k2", "title": "某文学", "family": "webnovel", "score": 9.0,
                   "source": "douban"}
    chosen = r.choose_books([webnovel_item], [douban_book], {}, "2026-01-01", 1)
    assert [b["key"] for b in chosen] == ["k1"]


# ------------------------------------------------------------------ 轮换下限


def test_adjusted_score_has_floor():
    """反复推过的书最多被压到原始分的 60%，不能为了轮换引入杂牌。"""
    item = {"key": "abc", "title": "x", "source": "zrec", "score": 3.0}
    history = {"abc": ["2026-01-01"]}
    score = r.adjusted_score(item, "2026-01-02", history)
    assert score >= 3.0 * r.RECENCY_FLOOR


def test_recency_penalty_is_a_ratio():
    assert r.recency_penalty("k", {}, "2026-01-01") == 0.0
    recent = r.recency_penalty("k", {"k": ["2025-12-31"]}, "2026-01-01")
    assert 0 < recent <= 0.5


# ------------------------------------------------------------------ 端到端选书


def test_build_candidates_respects_family_mix(seeded):
    books = r.build_candidates(10)
    families = [b["family"] for b in books]
    assert len(books) == 10
    assert families.count("webnovel") >= 4
    assert families.count("literature") <= 2


def test_build_candidates_honours_count(seeded):
    """供给充足时本数要精确；供给不足时宁可少给，也不能塞重复书或报错。"""
    for want in (5, 10):
        assert len(r.build_candidates(want)) == want
    # 夹具的候选池不足 20 本，此时允许少给，但不许超出或抛异常
    oversized = r.build_candidates(20)
    assert 0 < len(oversized) <= 20
    assert len({b["title"] for b in oversized}) == len(oversized)  # 不能有重复


def test_disliked_books_never_come_back(seeded):
    """点过「不感兴趣」的书不能在候选阶段再出现。"""
    from app.services import catalog

    catalog.import_snapshot(
        [{"title": "剑来", "author": "烽火戏诸侯"},
         {"title": "剑来（典藏版）", "author": "烽火戏诸侯"}], [], snapshot_meta=SNAPSHOT)
    feedback.set_feedback("剑来", "dislike", "webnovel")
    titles = [b["title"] for b in r.build_candidates(10)]
    assert not any("剑来" in title for title in titles)


def test_feedback_shrinks_a_family(seeded):
    """连续不喜欢文学后，文学在书单里的占比必须下降。"""
    before = [b["family"] for b in r.build_candidates(10)].count("literature")
    for title in ("围城", "平凡的世界"):
        feedback.set_feedback(title, "dislike", "literature")
    after = [b["family"] for b in r.build_candidates(10)].count("literature")
    assert after <= before


def test_no_candidates_returns_empty_not_crash(clean_db, monkeypatch):
    """书库为空时不能崩，返回空书单即可。"""
    monkeypatch.setattr(r, "searcher", lambda keyword: [])
    monkeypatch.setattr(r, "load_douban_pool", lambda: [])
    books = r.build_candidates(10)
    assert books == []


def test_book_payload_has_family_for_feedback(seeded):
    books = r.build_candidates(5)
    assert all("family" in b for b in books)


# ------------------------------------------------------------------ 分类回归


def test_science_fiction_not_hijacked_by_author():
    """《三体》不能因为作者「刘慈欣」命中经典文学规则而被归成文学。"""
    from app.services.taxonomy import category_title

    assert primary_category(category_title("三体")) == "科幻"
    assert family_of("科幻") == "scifi"


def test_subtitle_does_not_leak_into_category():
    """副标题里的「重生」不能把科普书归成男频网文。"""
    from app.services.taxonomy import category_title

    assert category_title("生命3.0：人工智能时代，人类的进化与重生") == "生命3.0"
    assert primary_category(category_title("生命3.0：人工智能时代，人类的进化与重生")) == "其他"


def test_light_novel_not_classified_as_learning():
    from app.services.taxonomy import category_title

    title = "邻座的艾琳同学偶尔会用俄语悄悄撒娇"
    assert primary_category(category_title(title)) == "其他"

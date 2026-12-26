"""多维标签、口味模型、换一批、补位、格式优先级。

这些是「一本书应该有 5~10 个标签」和「踩完要立刻补位」两条需求对应的用例。
"""
from __future__ import annotations

import pytest
from app.services import taste
from app.services.tags import DIMENSIONS, tag_book

# ------------------------------------------------------------------ 标签


def test_book_gets_five_to_ten_tags():
    for title, category in [
        ("剑来", "男频网文"),
        ("三体", "科幻"),
        ("盗墓笔记", "悬疑盗墓推理"),
        ("蛤蟆先生去看心理医生", "心理学自助"),
    ]:
        tags = tag_book(title, category=category)
        assert 5 <= len(tags) <= 10, f"{title} 只打了 {len(tags)} 个标签：{tags}"


def test_tags_span_multiple_dimensions():
    """不能所有标签都落在同一个维度里。"""
    tags = tag_book("剑来", category="男频网文")
    dimensions = {d for d, _, _ in tags}
    assert len(dimensions) >= 4


def test_mutually_exclusive_dimensions_not_contradictory():
    """基调/节奏/时代/受众各只能有一个标签，不能既快节奏又慢热。"""
    for title, category in [("欢迎进入梦魇直播间", "无限流惊悚"), ("剑来", "男频网文")]:
        tags = tag_book(title, category=category)
        for dim in ("tone", "pace", "era", "audience"):
            hits = [t for d, t, _ in tags if d == dim]
            assert len(hits) <= 1, f"{title} 的 {dim} 出现多个：{hits}"


def test_genre_inferred_for_sci_fi():
    tags = dict((d, t) for d, t, _ in tag_book("三体", category="科幻"))
    assert tags.get("genre") == "科幻"
    assert tags.get("era") == "未来"


def test_unknown_title_still_gets_minimum_tags():
    tags = tag_book("一本完全不认识的书", category="其他")
    assert len(tags) >= 5


def test_empty_title_returns_nothing():
    assert tag_book("") == []


def test_all_dimensions_have_rules():
    assert set(DIMENSIONS) == {"genre", "tone", "pace", "era", "audience", "theme"}
    for name, rules in DIMENSIONS.items():
        assert rules, f"{name} 维度没有规则"


# ------------------------------------------------------------------ 口味模型


def test_like_raises_tag_preference(clean_db):
    tags = tag_book("剑来", category="男频网文")
    before = taste.expected_tags(tags)
    for _ in range(3):
        taste.update(tags, liked=True)
    after = taste.expected_tags(tags)
    assert after > before


def test_dislike_lowers_tag_preference(clean_db):
    tags = tag_book("剑来", category="男频网文")
    before = taste.expected_tags(tags)
    for _ in range(3):
        taste.update(tags, liked=False)
    after = taste.expected_tags(tags)
    assert after < before


def test_feedback_affects_multiple_dimensions(clean_db):
    """点一次赞应该改动这本书命中的每个标签，而不是只有一个维度。"""
    tags = tag_book("剑来", category="男频网文")
    taste.update(tags, liked=True)
    learned = taste.load_taste()
    assert len(learned) == len(tags)
    assert len({key.split(":")[0] for key in learned}) >= 4


def test_sampling_is_not_deterministic(clean_db):
    """Thompson 采样要带方差，否则「换一批」换不出新东西。"""
    tags = tag_book("剑来", category="男频网文")
    scores = {round(taste.score_tags(tags), 6) for _ in range(30)}
    assert len(scores) > 1


def test_reset_clears_learning(clean_db):
    tags = tag_book("剑来", category="男频网文")
    taste.update(tags, liked=True)
    assert taste.load_taste()
    taste.reset_taste()
    assert taste.load_taste() == {}


def test_bias_reports_direction(clean_db):
    tags = tag_book("剑来", category="男频网文")
    for _ in range(3):
        taste.update(tags, liked=True)
    bias = taste.bias()
    assert bias
    assert all(0.0 <= v <= 1.0 for v in bias.values())


# ------------------------------------------------------------------ 换一批 / 补位


@pytest.fixture()
def seeded_with_pool(clean_db, monkeypatch):
    from app.services import catalog
    from app.services import recommender as r

    # 候选要给够：书单 5 本 + 池子还要能补位和换一批
    # 候选要给够，而且书名必须能命中分类规则（否则会被当成「其他」过滤掉）
    snapshot = {
        "zrecommend": [{"title": t, "author": "某作者"} for t in
                       ["完美世界", "宿命之环", "大奉打更人", "诡秘之主", "雪中悍刀行",
                        "剑来", "道诡异仙", "神秘复苏"]],
        "zlib_hot_queries": {
            "玄幻": [{"title": t, "author": "某作者", "language": "chinese", "rating": 5.0}
                     for t in ["斗破苍穹", "武动乾坤", "大主宰", "神墓", "吞噬星空",
                               "凡人修仙传", "遮天", "圣墟"]],
            "悬疑": [{"title": t, "author": "某作者", "language": "chinese", "rating": 5.0}
                     for t in ["白夜行", "恶意", "解忧杂货店", "嫌疑人X的献身",
                               "幻夜", "放学后", "秘密", "红手指"]],
        },
    }
    catalog.import_snapshot([{"title": "剑来", "author": "烽火戏诸侯"}], [], snapshot_meta=snapshot)
    monkeypatch.setattr(r, "searcher", lambda keyword: [])
    monkeypatch.setattr(r, "load_douban_pool", lambda: [])
    return r


def test_generate_stores_candidate_pool(seeded_with_pool):
    r = seeded_with_pool
    data = r.generate(5)
    stored = r.get_booklist(data["day"])
    assert stored is not None
    assert "pool" in stored
    assert len(stored["pool"]) > 0


def test_reshuffle_changes_the_list(seeded_with_pool):
    r = seeded_with_pool
    first = {b["title"] for b in r.generate(5)["books"]}
    second = {b["title"] for b in r.reshuffle(5)["books"]}
    assert second, "换一批不能返回空书单"
    assert first != second or len(first) < 2


def test_refresh_replaces_current_titles(seeded_with_pool):
    r = seeded_with_pool
    first = {b["title"] for b in r.generate(5)["books"]}
    refreshed = r.refresh(5)
    second = {b["title"] for b in refreshed["books"]}
    assert second, "刷新推荐不能返回空书单"
    assert first.isdisjoint(second), "刷新推荐后不应还是当前这批书"


def test_refill_after_dislike_keeps_count(seeded_with_pool):
    """踩掉一本要立刻补一本上来，书单数量不能掉。"""
    from app.services import feedback

    r = seeded_with_pool
    data = r.generate(5)
    want = len(data["books"])
    assert want >= 2

    victim = data["books"][0]["title"]
    feedback.set_feedback(victim, "dislike", data["books"][0].get("family", ""))
    after = r.refill()

    titles = {b["title"] for b in after["books"]}
    assert victim not in titles, "踩掉的书还在"
    assert len(after["books"]) == want, f"补位后只剩 {len(after['books'])} 本，应为 {want}"


def test_refill_never_returns_disliked_books(seeded_with_pool):
    from app.services import feedback

    r = seeded_with_pool
    data = r.generate(5)
    for book in data["books"][:2]:
        feedback.set_feedback(book["title"], "dislike", book.get("family", ""))
    after = r.refill()
    disliked = feedback.disliked_keys()
    assert not ({b.get("key") for b in after["books"]} & disliked)


def test_auto_refill_default_is_on(auth_client):
    settings = auth_client.get("/api/settings").json()["settings"]
    assert settings.get("auto_refill") is True


def test_auto_refill_can_be_disabled(auth_client):
    body = auth_client.put("/api/settings", json={"auto_refill": False}).json()["settings"]
    assert body["auto_refill"] is False


def test_dislike_refills_when_enabled(auth_client, seeded_with_pool):
    """开关打开时，踩掉一本要自动补位。"""
    r = seeded_with_pool
    data = r.generate(5)
    want = len(data["books"])
    assert want >= 2
    victim = data["books"][0]["title"]

    resp = auth_client.post("/api/feedback",
                            json={"title": victim, "verdict": "dislike"})
    body = resp.json()
    assert body.get("auto_refill") is True
    booklist = body.get("booklist") or {}
    assert len(booklist.get("books") or []) == want
    assert victim not in {b["title"] for b in booklist["books"]}


def test_dislike_does_not_refill_when_disabled(auth_client, seeded_with_pool):
    """开关关掉时，踩掉就少一本，等用户自己点换一批。"""
    r = seeded_with_pool
    auth_client.put("/api/settings", json={"auto_refill": False})
    data = r.generate(5)
    want = len(data["books"])
    assert want >= 2
    victim = data["books"][0]["title"]

    body = auth_client.post("/api/feedback",
                            json={"title": victim, "verdict": "dislike"}).json()
    assert body.get("auto_refill") is False
    # 不补位，但被踩的书仍要从书单里拿掉，只是数量会少一本
    booklist = body.get("booklist") or {}
    assert victim not in {b["title"] for b in (booklist.get("books") or [])}
    assert len(booklist.get("books") or []) == want - 1


# ------------------------------------------------------------------ 格式优先级


def test_format_priority_is_configurable(auth_client):
    payload = {"format_priority": ["pdf", "epub", "azw3"], "format_disabled": ["azw3"]}
    body = auth_client.put("/api/settings", json=payload).json()["settings"]
    assert body["format_priority"] == ["pdf", "epub", "azw3"]
    assert body["format_disabled"] == ["azw3"]


def test_pick_best_follows_configured_order(clean_db):
    from app import config
    from app.services.zlib_client import pick_best

    config.save_settings({"format_priority": ["pdf", "epub"], "format_disabled": []})
    cards = [
        {"title": "书", "href": "/b/1", "extension": "epub", "rating": "5.0", "language": "chinese"},
        {"title": "书", "href": "/b/2", "extension": "pdf", "rating": "4.0", "language": "chinese"},
    ]
    assert pick_best(cards)["extension"] == "pdf"


def test_pick_best_skips_disabled_formats(clean_db):
    from app import config
    from app.services.zlib_client import pick_best

    config.save_settings({"format_priority": ["pdf", "epub"], "format_disabled": ["pdf"]})
    cards = [
        {"title": "书", "href": "/b/1", "extension": "epub", "rating": "5.0", "language": "chinese"},
        {"title": "书", "href": "/b/2", "extension": "pdf", "rating": "5.0", "language": "chinese"},
    ]
    assert pick_best(cards)["extension"] == "epub"

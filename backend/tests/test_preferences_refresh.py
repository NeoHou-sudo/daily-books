"""男频网文偏好、反馈家族归一化、刷新换一批。"""
from __future__ import annotations

from app import config
from app.services import feedback, recommender


def test_normalize_feedback_family_labels():
    assert feedback.normalize_family("经典文学") == "literature"
    assert feedback.normalize_family("历史社科") == "history"
    assert feedback.normalize_family("男频网文") == "webnovel"
    assert feedback.normalize_family("webnovel") == "webnovel"
    assert feedback.normalize_family("") == ""


def test_family_bias_normalizes_chinese_categories(clean_db):
    feedback.set_feedback("红楼梦", "dislike", "经典文学")
    feedback.set_feedback("剑来", "like", "男频网文")
    bias = feedback.family_bias()
    assert bias["literature"] < 1.0
    assert bias["webnovel"] > 1.0
    rows = feedback.list_feedback()
    fams = {r["title"]: r["family"] for r in rows}
    assert fams["红楼梦"] == "literature" and fams["剑来"] == "webnovel"


def test_preferred_families_boost_weight_and_quota(clean_db):
    from app.services import taxonomy

    base = recommender.family_weights({}, preferred=[])
    boosted = recommender.family_weights({}, preferred=["webnovel"])
    assert boosted["webnovel"] == base["webnovel"] * recommender.PREFERRED_FAMILY_BOOST
    # 明确偏好不受历史误点降权影响
    biased = recommender.family_weights({"webnovel": 0.5}, preferred=["webnovel"])
    assert biased["webnovel"] >= base["webnovel"] * recommender.PREFERRED_FAMILY_BOOST
    q_plain = recommender.allocate_family_quota(30, base, {}, explore=0.0)
    q_focus = recommender.allocate_family_quota(30, boosted, {}, explore=0.0)
    assert q_focus["webnovel"] > q_plain["webnovel"]
    # 男频方向必须在配额里占多数
    assert q_focus["webnovel"] >= taxonomy.MAX_WEIGHT * 0 + 10


def test_preferred_setting_drives_family_weights(clean_db):
    config.save_settings({"preferred_families": ["webnovel"]})
    assert recommender.preferred_families() == ["webnovel"]
    w = recommender.family_weights({})
    assert w["webnovel"] > w["literature"] * 5


def test_webnovel_hot_query_titles_are_not_dropped_as_other(clean_db, monkeypatch):
    """玄幻热词结果的书名往往不含「玄幻」（如《武动乾坤》），不能因分类=其他被丢掉。"""
    from app.services import catalog

    snapshot = {
        "zlib_hot_queries": {
            "玄幻": [
                {"title": "武动乾坤", "author": "天蚕土豆", "language": "chinese", "rating": 5.0},
                {"title": "凡人修仙传", "author": "忘语", "language": "chinese", "rating": 5.0},
            ],
        },
        "zrecommend": [],
    }
    catalog.import_snapshot([], [], snapshot_meta=snapshot)
    catalog.import_snapshot([], [], snapshot_meta=snapshot)  # idempotent
    zrec, zhot = recommender.build_online_candidates(
        [], [], snapshot["zlib_hot_queries"], [], owned=set(), excluded=set(),
    )
    titles = {x["title"] for x in zhot}
    assert {"武动乾坤", "凡人修仙传"} <= titles
    assert all(x["family"] == "webnovel" for x in zhot)

"""分类规则（纯函数，不碰网络和数据库）。"""
from __future__ import annotations

from app.services import taxonomy as t


def test_primary_category_matches_known_titles():
    assert t.primary_category("诡秘之主") == "男频网文"
    assert t.primary_category("盗墓笔记") == "悬疑盗墓推理"
    assert t.primary_category("三体") == "科幻"
    assert t.primary_category("蛤蟆先生去看心理医生") == "心理学自助"
    assert t.primary_category("全球通史") == "历史社科"
    assert t.primary_category("某个完全不认识的标题") == "其他"


def test_accounting_book_goes_to_business():
    # 「会计」规则排在「学习考证」前面，会计类书目应归到商业财会
    assert t.primary_category("注册会计师考试题库") == "商业财会"


def test_science_fiction_classified_by_title_not_author():
    # 分类只看书名：不能因为作者「刘慈欣」命中经典文学规则就把《三体》归错类
    assert t.primary_category("三体") == "科幻"


def test_core_key_normalises_editions():
    assert t.core_key("三体（全三册）") == t.core_key("三体")
    assert t.core_key("斗破苍穹：典藏版") == t.core_key("斗破苍穹")
    assert t.core_key("") == ""


def test_core_key_distinguishes_different_books():
    assert t.core_key("三体") != t.core_key("三体Ⅱ黑暗森林")


def test_display_title_strips_marketing_brackets():
    assert t.display_title("三体（典藏纪念版）") == "三体"
    assert t.display_title("The Three-Body Problem = 三体") == "The Three-Body Problem"


def test_adult_words_flagged():
    assert t.is_explicit_adult("（略）版斗破") is True
    assert t.is_explicit_adult("斗破苍穹") is False


def test_hidden_categories_are_not_public():
    assert "成人向加料" in t.HIDDEN_CATEGORIES

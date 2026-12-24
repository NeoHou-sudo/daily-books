"""多维度标签体系。

一本书不该只有一个分类。这里用 6 个维度描述一本书：
题材、基调、节奏、时代、受众、主题，每本命中 5~10 个标签。

标签只从书名 / 作者 / 分类里用规则匹配得到，不依赖网络和大模型，
所以导入几万本也很快。大模型可以事后补标（见 `llm_tags()`）。

标签的用途：
- 展示（一本书显示它命中哪些标签）
- 口味建模（每个标签独立学习用户的偏好，见 `services.taste`）
"""
from __future__ import annotations

import re
from typing import Iterable

from .taxonomy import clean_text, primary_category

# 维度 -> {标签: 匹配规则}
# 顺序有意义：先匹配到的优先，每维最多取 MAX_PER_DIM 个
DIMENSIONS: dict[str, dict[str, str]] = {
    "genre": {
        "玄幻": r"玄幻|斗破|完美世界|遮天|辰东|天蚕土豆|大主宰|武动乾坤",
        "仙侠": r"仙侠|修仙|修真|剑来|凡人|诛仙|飞升|渡劫",
        "武侠": r"武侠|江湖|金庸|古龙|雪中悍刀行|一刀",
        "都市": r"都市|重生|官场|职场|总裁|豪门|商战",
        "历史": r"历史|秦汉|大明|三国|王朝|帝国|唐|宋|明|清|战国",
        "科幻": r"科幻|三体|沙丘|星际|赛博|宇宙|机器人|未来",
        "悬疑": r"悬疑|惊悚|恐怖|鬼|盗墓|诡|阴|尸|灵异",
        "推理": r"推理|侦探|东野圭吾|福尔摩斯|狄仁杰|案件|谋杀",
        "言情": r"言情|爱情|恋|婚|宠|撩",
        "军事": r"军事|战争|谍战|抗战|兵|军",
        "游戏": r"游戏|电竞|副本|系统|无限流|直播",
        "文学": r"文学|散文|诗歌|小说集|名著|经典",
        "纪实": r"纪实|传记|回忆录|口述|访谈",
        "心理": r"心理|情绪|焦虑|治愈|自控",
    },
    "tone": {
        "热血": r"热血|爽文|逆袭|升级|战力|称霸|崛起",
        "黑暗": r"黑暗|恐怖|惊悚|死亡|绝望|血|诡",
        "治愈": r"治愈|温暖|温柔|日常|小确幸|疗愈",
        "轻松": r"轻松|搞笑|沙雕|欢乐|逗|萌",
        "虐心": r"虐|悲剧|遗憾|意难平|be",
        "沉重": r"沉重|史诗|苦难|时代|战争|灾难",
        "冷峻": r"冷峻|硬核|理性|纪实|真相",
        "荒诞": r"荒诞|讽刺|黑色幽默|魔幻现实",
    },
    "pace": {
        "快节奏": r"爽文|打脸|无敌|系统|副本|直播|逆袭",
        "慢热": r"慢热|细腻|铺垫|长线|群像|史诗",
        "日常流": r"日常|生活|美食|种田|经营|开店",
        "单元剧": r"单元|短篇|故事集|系列",
    },
    "era": {
        "古代": r"古代|朝代|秦汉|唐|宋|明|清|江湖|宫廷|王朝",
        "民国": r"民国|抗战|旧上海",
        "现代": r"现代|当代|都市|职场|现实",
        "未来": r"未来|科幻|星际|赛博|末世",
        "架空": r"架空|异世界|奇幻|大陆|帝国|魔法",
    },
    "audience": {
        "男频": r"男频|男主|兄弟|热血|玄幻|仙侠|武侠|官场|军",
        "女频": r"女频|女主|爱情|宫廷|宅斗|宠|婚",
        "青少年": r"青少|校园|青春|成长|少年",
        "大众": r"通识|入门|科普|大众|历史|心理",
    },
    "theme": {
        "成长": r"成长|少年|历练|修行|蜕变|觉醒",
        "复仇": r"复仇|报仇|清算|雪恨",
        "权谋": r"权谋|宫斗|朝堂|官场|政治|权术|斗争",
        "爱情": r"爱情|恋|婚|情深|告白",
        "友情": r"友情|兄弟|伙伴|团队|战友",
        "生存": r"生存|末日|灾难|逃杀|求生|废土",
        "冒险": r"冒险|探险|寻宝|秘境|旅",
        "救赎": r"救赎|原谅|和解|赎罪",
        "探索": r"探索|真相|秘密|谜|调查|考古",
        "知识": r"通识|入门|科普|教程|原理|指南",
    },
}

# 每维最多取几个标签。基调/节奏/时代/受众是互斥的，一本书不可能
# 同时"快节奏"又"慢热"，所以这些维度只取 1 个。
MAX_PER_DIM = {"genre": 2, "theme": 2, "tone": 1, "pace": 1, "era": 1, "audience": 1}
DEFAULT_PER_DIM = 1

# 分类（旧体系的单一 category）直接映射成题材标签，保证每本书至少有 genre
CATEGORY_TO_GENRE = {
    "男频网文": "玄幻",
    "无限流惊悚": "游戏",
    "悬疑盗墓推理": "悬疑",
    "心理学自助": "心理",
    "历史社科": "历史",
    "经典文学": "文学",
    "科幻": "科幻",
    "商业财会": "商业",
    "学习考证": "学习",
    "其他": "",
}

# 分类 -> 受众，比规则匹配可靠
CATEGORY_TO_AUDIENCE = {
    "男频网文": "男频",
    "无限流惊悚": "男频",
    "悬疑盗墓推理": "大众",
    "心理学自助": "心理",
    "历史社科": "大众",
    "经典文学": "大众",
    "科幻": "大众",
    "商业财会": "大众",
    "学习考证": "大众",
    "其他": "大众",
}

# 题材 -> 默认时代/基调。规则匹配不到时按这个推断，比一律"现代/慢热"准。
GENRE_ERA = {
    "玄幻": "架空", "仙侠": "架空", "武侠": "古代", "历史": "古代",
    "科幻": "未来", "游戏": "架空", "军事": "现代", "都市": "现代",
    "心理": "现代", "商业": "现代", "学习": "现代", "文学": "现代",
    "纪实": "现代", "言情": "现代", "悬疑": "现代", "推理": "现代",
}
GENRE_TONE = {
    "玄幻": "热血", "仙侠": "热血", "武侠": "热血", "军事": "热血",
    "游戏": "热血", "悬疑": "冷峻", "推理": "冷峻", "恐怖": "黑暗",
    "文学": "沉重", "纪实": "理性", "心理": "理性", "商业": "理性",
    "学习": "理性", "历史": "沉重", "科幻": "冷峻",
}

# 这些标签不是"题材"，单独处理（用于心理/商业/学习等非虚构）
_NONFICTION_HINT = re.compile(r"心理|自助|商业|经济|管理|会计|考试|教程|通识|科普|历史")


def _match_dimension(text: str, dimension: str) -> list[str]:
    """在一个维度里按规则顺序匹配，最多返回 MAX_PER_DIM 个标签。"""
    rules = DIMENSIONS.get(dimension) or {}
    limit = MAX_PER_DIM.get(dimension, DEFAULT_PER_DIM)
    hits: list[str] = []
    for tag, pattern in rules.items():
        if tag in hits:
            continue
        if re.search(pattern, text, re.I):
            hits.append(tag)
            if len(hits) >= limit:
                break
    return hits


def tag_book(title: str, author: str = "", category: str = "",
             note: str = "") -> list[tuple[str, str, float]]:
    """给一本书打多维标签，返回 [(维度, 标签, 权重), ...]。

    权重：主匹配 1.0，次匹配 0.6。用权重而不是 0/1，是为了让
    "这本书是玄幻，也带一点武侠"这种关系能被口味模型区分开。
    """
    title = clean_text(title)
    if not title:
        return []
    if not category:
        category = primary_category(title)
    # 匹配文本：书名权重最高，作者/备注只作补充
    text = f"{title} {clean_text(author)} {clean_text(note)}"

    tags: list[tuple[str, str, float]] = []
    seen: set[str] = set()

    for dimension in DIMENSIONS:
        hits = _match_dimension(text, dimension)
        for index, tag in enumerate(hits):
            key = f"{dimension}:{tag}"
            if key in seen:
                continue
            seen.add(key)
            tags.append((dimension, tag, 1.0 if index == 0 else 0.6))

    # 题材兜底：规则没匹配上题材时，用分类映射
    if not any(d == "genre" for d, _, _ in tags):
        genre = CATEGORY_TO_GENRE.get(category, "")
        if genre:
            tags.append(("genre", genre, 1.0))
            seen.add(f"genre:{genre}")

    # 非虚构兜底：心理/商业/学习类书常常一个基调都匹配不到
    if _NONFICTION_HINT.search(text):
        if not any(d == "tone" for d, _, _ in tags):
            tags.append(("tone", "理性", 1.0))
        if not any(d == "theme" for d, _, _ in tags):
            tags.append(("theme", "知识", 0.8))

    # 受众兜底：用分类映射，比关键词猜更准
    if not any(d == "audience" for d, _, _ in tags):
        audience = CATEGORY_TO_AUDIENCE.get(category, "大众")
        if audience:
            tags.append(("audience", audience, 0.7))
            seen.add(f"audience:{audience}")

    # 仍不足 5 个才用兜底，权重压低；时代和基调优先按题材推断
    main_genre = next((t for d, t, _ in tags if d == "genre"), "")
    fallbacks = [
        ("era", GENRE_ERA.get(main_genre, "现代"), 0.4),
        ("tone", GENRE_TONE.get(main_genre, "理性"), 0.4),
        ("pace", "慢热", 0.35),
        ("theme", "探索", 0.35),
    ]
    for dimension, tag, weight in fallbacks:
        if len(tags) >= 5:
            break
        # 该维度已经有标签就不要再补，否则会出现「快节奏 + 慢热」这种矛盾组合
        if any(d == dimension for d, _, _ in tags):
            continue
        key = f"{dimension}:{tag}"
        if key not in seen:
            seen.add(key)
            tags.append((dimension, tag, weight))

    return tags[:10]


def tag_keys(title: str, author: str = "", category: str = "") -> list[str]:
    """只要标签键（`维度:标签`），用于口味模型。"""
    return [f"{d}:{t}" for d, t, _ in tag_book(title, author, category)]


def all_tag_labels() -> list[tuple[str, str]]:
    """所有可用的 (维度, 标签)，给后台做筛选和统计。"""
    out: list[tuple[str, str]] = []
    for dimension, rules in DIMENSIONS.items():
        for tag in rules:
            out.append((dimension, tag))
    return out


def summarise(tags: Iterable[tuple[str, str, float]]) -> str:
    """把标签拼成一句人话，用于前端展示。"""
    return " · ".join(tag for _, tag, _ in tags)

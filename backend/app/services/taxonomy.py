"""分类规则与标题归一化（书单推荐与线上书库目录共用）。

从旧项目 `reading/daily.py` 移植：`RULES` / `primary_category()` / `core_key()` /
`display_title()` 以及偏好家族、热门搜索白名单、作者提示等常量。这里是纯函数，
不碰数据库也不发网络请求，方便被 services.recommender 与 services.catalog 共用。
"""
from __future__ import annotations

import re

# ------------------------------------------------------------------ 分类规则

# 线上书库 / Z-Recommend / Z-Library 热门搜索共用；顺序即优先级（先命中先归类）。
RULES: list[tuple[str, str]] = [
    ("成人向加料", r"加料|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|乱伦"),
    ("无限流惊悚", r"无限恐怖|惊悚乐园|十日终焉|女寝大逃亡|废土世界|赛博游戏|王牌进化|无限流|无限游戏|无限列车|梦魇直播|饥饿学院|地球上线|万有引力|逃生|无限公路"),
    ("男频网文", r"斗破|完美世界|诡秘|宿命之环|高武|雪中悍刀行|剑来|大奉|道诡异仙|神秘复苏|我真是大明星|极品家丁|赘婿|回到明朝当王爷|始皇家的好圣孙|大秦|官道之色戒|权财|极品公子|超神机械师|星战|机动风暴|界王|进化危机|重生|重活了|斩神|官场|玄幻|仙侠|武侠"),
    ("悬疑盗墓推理", r"盗墓笔记|鬼吹灯|藏海花|沙海|极海听雷|法医秦明|白夜行|东野圭吾|沉默的巡游|怨气撞铃|七根凶简|半妖司藤|司藤|阿加莎|福尔摩斯|狄仁杰|悬疑|推理|同名同姓受害者协会|长长的回廊"),
    ("心理学自助", r"心理学|微反应|微表情|自控力|蛤蟆先生|被讨厌的勇气|怀斯曼|乌合之众|底层逻辑|你当像鸟|思考，快与慢|影响力|自我|焦虑|情绪|治愈|心理"),
    ("历史社科", r"历史|秦汉|王朝|帝国|地中海|佩拉宫|春之祭|劳伦斯|人类简史|全球通史|万历十五年|曾国藩|毛泽东|毛选|资本论|传统文化|中国文化|萨申卡|人类|文明|政治"),
    ("科幻", r"三体|沙丘|科幻"),
    ("经典文学", r"小王子|围城|红楼梦|百年孤独|余华|莫言|繁花|平凡的世界|窄门|金瓶梅|世界文学|村上春树|文学|龙族|哈利波特|甄嬛|马伯庸|长安的荔枝|Mango|小屁孩|金庸|鲁迅|沈从文|老舍|张爱玲|贾平凹|路遥|刘慈欣"),
    ("商业财会", r"会计|MBA|市场营销|管理|商业|财务|经济|富爸爸|会计准则|经营管理|管理学"),
    ("学习考证", r"俄语|网络工程师|初中|题库|教程|注册会计师|考试|词汇"),
]

# 公开输出（标签、画像、书单）里需要隐藏的类别。
HIDDEN_CATEGORIES: frozenset[str] = frozenset({"成人向加料"})

# 标题里的（略）用词：任何候选先过滤一遍。
ADULT_WORDS = re.compile(
    r"（略）|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|"
    r"九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|NTL"
)
# 杂志/教材/合订本等不适合放进每日书单的极端词。
HOT_BANNED = re.compile(
    r"杂志|周刊|半月刊|增刊|月刊|年鉴|资料|教材|习题|指南|入门|教程|手册|百科|词典|字典|"
    r"语法|速成|题集|题库|真题|模拟|词汇|讲义|大纲|写作|文秘|申论|面试|高考|中考|初中|"
    r"小学|高中|大学|教研|教学|备课|练习|试卷|同步|必修|选修|四级|六级|套装|全集|大全集|"
    r"合集|全\d+[册部卷种]|共\d+[册部卷种]|小说集|作品集|精选集|文集|读库|书系|丛书|期刊|"
    r"日报|专刊|精选|文史资料|目录|评论|系列|大全|三部曲|年鉴|文集|"
    # 实测从 Z-Library 热门搜索里混进来的低质类型：合集/大系/套装/教材/杂志副刊
    r"大系|严选集|经典集|必读|选集|部装|\d+部装|译文版|人教版|教辅|习题集|"
    r"科幻世界|读库|知音|故事会|意林|读者文摘|"      # 期刊/杂志名

    r"\d+\s*[-–—~至]\s*\d+|"                       # 卷数范围：镖人1-10
    r"[一二三四五六七八九十]+至[一二三四五六七八九十\d]+[卷册部]"  # 一至七卷
)
# Z-Recommend 中动辄几十册的大部头，日常阅读门槛高，先从简。
BIG_BOX = re.compile(r"大全集|全\d+[册部卷种]|共\d+[册部卷种]|套装共|全\d+部")

# 分类 -> 偏好家族（用于打分加权，也用于豆瓣分类映射）。
FAMILY_OF_CATEGORY: dict[str, str] = {
    "男频网文": "webnovel",
    "无限流惊悚": "webnovel",
    "成人向加料": "webnovel",
    "悬疑盗墓推理": "suspense",
    "心理学自助": "psychology",
    "历史社科": "history",
    "经典文学": "literature",
    "科幻": "scifi",
    "商业财会": "business",
    "学习考证": "learning",
}
# 书库实际占比 + Z-Recommend 里大量盗墓/悬疑带来的上调。
INTEREST_WEIGHTS: dict[str, float] = {
    "webnovel": 0.46,
    "suspense": 0.14,
    "psychology": 0.13,
    "history": 0.12,
    "literature": 0.11,
    "business": 0.05,
    "learning": 0.06,
    "scifi": 0.04,
}
MAX_WEIGHT = max(INTEREST_WEIGHTS.values())

# 线上书库热门搜索词；白名单把每个词限制在它真正对应的分类里。
HOT_QUERIES = ["玄幻", "无限流", "悬疑", "官场", "历史", "商业"]
HOT_ALLOWED: dict[str, set[str]] = {
    "玄幻": {"男频网文"},
    "无限流": {"无限流惊悚"},
    "悬疑": {"悬疑盗墓推理"},
    "官场": {"男频网文"},
    "历史": {"历史社科"},
    "商业": {"商业财会"},
}
# 这些搜索词按优先级过滤，但允许落入的类别比 HOT_ALLOWED 更宽。
HOT_RELAXED: dict[str, set[str]] = {
    "仙侠": {"男频网文", "经典文学"},
    "都市": {"男频网文"},
    "武侠": {"男频网文", "经典文学"},
    "推理": {"悬疑盗墓推理"},
    "心理学": {"心理学自助"},
    "文学": {"经典文学"},
    "科幻": {"科幻"},
    "会计": {"商业财会"},
    "俄语": {"学习考证"},
    "重生": {"男频网文"},
}
# 快照里作者字段为空时的人工补充（书单里作者列不该留空）。
AUTHOR_HINTS: dict[str, str] = {
    "剑来": "烽火戏诸侯",
    "我在无限游戏里封神": "壶鱼辣椒",
    "万有引力": "骑鲸南去",
    "欢迎进入梦魇直播间": "桑沃",
    "最后的狄仁杰": "唐隐",
    "长长的回廊": "东野圭吾",
    "侯卫东官场笔记": "小桥老树",
    "认识商业": "威廉·尼克尔斯",
    "历史的荣耀": "张明扬",
    "遮天": "辰东", "神墓": "辰东", "圣墟": "辰东", "完美世界": "辰东",
    "武动乾坤": "天蚕土豆", "大主宰": "天蚕土豆",
    "凡人修仙传": "忘语", "吞噬星空": "我吃西红柿",
    "宿命之环": "爱潜水的乌贼", "诡秘之主": "爱潜水的乌贼",
    "大奉打更人": "卖报小郎君", "雪中悍刀行": "烽火戏诸侯",
    "道诡异仙": "狐尾的笔", "神秘复苏": "佛前献花",
}

# 豆瓣标签/栏目 -> 偏好家族。
DOUBAN_FAMILY: dict[str, str] = {
    "心理学": "psychology",
    "历史": "history",
    "中国史": "history",
    "历史文化": "history",
    "社会纪实": "history",
    "小说": "literature",
    "文学": "literature",
    "推理": "suspense",
    "悬疑": "suspense",
    "商业": "business",
    "经济": "business",
    "传记": "history",
}
FAMILY_TO_CATEGORY: dict[str, str] = {
    "webnovel": "男频网文",
    "suspense": "悬疑盗墓推理",
    "psychology": "心理学自助",
    "history": "历史社科",
    "literature": "经典文学",
    "business": "商业财会",
    "scifi": "科幻",
    "learning": "学习考证",
}

EDITIONS = [
    "出版精校版", "校对版全本", "珍藏八改版", "精校版", "校对版", "全本", "全集",
    "套装", "番外", "最新版", "完结", "修订版", "新版", "珍藏版", "典藏版", "纪念版",
    "精装版", "平装版",
]
COLLECTION_AUTHORS = {"余华", "东野圭吾", "莫言", "马伯庸", "法医秦明"}


# ------------------------------------------------------------------ 文本工具


def clean_text(text: object) -> str:
    """压平空白，转字符串。"""
    return re.sub(r"\s+", " ", str(text or "").strip())


# 叙事类标记：带这些词的书是小说/轻小说，不是「学习考证」或「商业财会」，
# 否则《邻座的艾琳同学偶尔会用俄语悄悄撒娇》会因为「俄语」被归成考证书。
NARRATIVE_MARKERS = re.compile(
    r"同学|少女|学妹|学姐|殿下|大人|公主|君|酱|恋爱|男友|女友|夫君|娘子|侯爷|王爷|江湖"
)
# 这两类误判代价最高：一本小说混进「学习考证」比漏一本难看得多
NARRATIVE_SENSITIVE = {"学习考证", "商业财会"}
# 标题党痕迹：拼凑的网文或成功学
BAIT_TITLE = re.compile(r"充满诱惑|无敌|神级|必看|震惊|爽文|超级爽|逆天|开挂")


def primary_category(text: str) -> str:
    """按 RULES 顺序返回第一个命中的分类；都不命中返回「其他」。"""
    text = text or ""
    for name, pattern in RULES:
        if not re.search(pattern, text, re.I):
            continue
        # 小说/轻小说不该被归到「学习考证」「商业财会」
        if name in NARRATIVE_SENSITIVE and NARRATIVE_MARKERS.search(text):
            continue
        return name
    return "其他"


def family_of(category: str) -> str:
    """分类 -> 偏好家族；未知分类归 other。"""
    return FAMILY_OF_CATEGORY.get(category, "other")


def display_title(title: str) -> str:
    """去掉电商式括号卖点，只保留书名主体。"""
    text = clean_text(title)
    text = re.split(r"[（(]", text, maxsplit=1)[0].strip()
    text = re.split(r"\s+=\s+|\s+:\s+", text, maxsplit=1)[0].strip()
    return text or clean_text(title)


def category_title(title: str) -> str:
    """分类用的主标题。

    `display_title()` 会保留副标题（「金瓶梅：崇祯本」要完整显示），但分类
    不能带副标题，否则「生命3.0：人工智能时代，人类的进化与重生」会因为
    副标题里的「重生」被误判成男频网文。这里只取冒号/破折号前的主名。
    """
    text = clean_text(title)
    text = re.split(r"[（(【\[]", text, maxsplit=1)[0]
    text = re.split(r"\s*[:：—–]\s*", text, maxsplit=1)[0]
    return text.strip() or clean_text(title)


def core_key(title: str) -> str:
    """标题归一化，用于把不同版本/册数识别为同一本书。

    冒号（半角/全角）一律当分隔符切掉：《斗破苍穹：典藏版》与《斗破苍穹》同键。
    """
    text = str(title or "")
    text = re.sub(r"[（(【\[].*?[）)】\]]", "", text)
    text = re.sub(r"\d+\s*[-~–—至到]\s*\d+", "", text)
    text = re.split(r"\s+=\s+|\s*[:：]\s*", text)[0]
    text = re.sub(r"[\s\-_—–·•:：,，.。!！?？'\"“”《》/\\|]+", "", text).lower()
    for word in sorted(EDITIONS, key=len, reverse=True):
        text = text.replace(word.lower(), "")
    text = re.sub(r"第[一二三四五六七八九十百零两0-9]+[卷册部集]", "", text)
    return text


def clean_author(author: object) -> str:
    """作者字段清理：去掉方括号补充、只取第一位、限长。"""
    text = clean_text(author)
    text = re.sub(r"\[.*?\]", "", text).strip()
    text = text.split(";")[0].strip()
    return text[:60]


def is_explicit_adult(title: str) -> bool:
    """标题是否命中（略）用词（这类书不进书单、不进目录标签）。"""
    return bool(ADULT_WORDS.search(title or ""))


def family_weight(category: str) -> float:
    """偏好权重归一化到 0~1，用于打分。"""
    return INTEREST_WEIGHTS.get(family_of(category), 0.02) / MAX_WEIGHT


def category_from_tags(tags: list[str], sections: list[str] | None = None) -> str:
    """豆瓣标签/栏目 -> 分类；认不出来返回「其他」。"""
    for raw in [*(sections or []), *tags]:
        key = str(raw or "").removeprefix("标签·")
        if key in DOUBAN_FAMILY:
            return FAMILY_TO_CATEGORY.get(DOUBAN_FAMILY[key], "其他")
    return "其他"


def category_from_douban(item: dict) -> str:
    """豆瓣条目分类：先看标签/栏目，再按标题+简介兜底。"""
    cat = category_from_tags(item.get("tags", []), item.get("sections", []))
    if cat != "其他":
        return cat
    return primary_category(" ".join([item.get("title", ""), item.get("abstract", "")]))

#!/usr/bin/env python3
"""每日 10 本书单（线上书库版）。

数据来源：
1. data/zlib_online.json：从授权 Z-Library 账号读到的线上书库、下载历史、
   Z-Recommend、Z-Library Most Popular 与中文热门搜索元数据（只存书名作者，
   不存密码、不存下载链接）。
2. 豆瓣读书公开的最受关注图书榜和标签页，用来补充「今天就能买到」的新书。

产出：out/latest.html / latest.md 以及按日期留档；只用标准库。
"""

from __future__ import annotations

import json
import math
import os
import random
import re
import sys
import time
import urllib.parse
import urllib.request
from collections import Counter
from datetime import date, datetime
from pathlib import Path
from html import escape as html_escape

BASE_DIR = Path(__file__).resolve().parent
CONFIG_FILE = BASE_DIR / "config.json"
OUT_DIR = BASE_DIR / "out"
ONLINE_FILE = BASE_DIR / "data" / "zlib_online.json"
DOUBAN_CACHE = BASE_DIR / "data" / "douban_pool.json"
HISTORY_FILE = OUT_DIR / "pick_history.json"
UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
)

# ---------------------------------------------------------------- 分类规则

# 线上书库 / Z-Recommend / Z-Library 热门搜索共用；顺序即优先级。
RULES = [
    ("（内容略）", r"（略）|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP|乱伦"),
    ("无限流惊悚", r"无限恐怖|惊悚乐园|十日终焉|女寝大逃亡|废土世界|赛博游戏|王牌进化|无限流|无限游戏|无限列车|梦魇直播|饥饿学院|地球上线|万有引力|逃生|无限公路"),
    ("男频网文", r"斗破|完美世界|诡秘|宿命之环|高武|雪中悍刀行|剑来|大奉|道诡异仙|神秘复苏|我真是大明星|极品家丁|赘婿|回到明朝当王爷|始皇家的好圣孙|大秦|官道之色戒|权财|极品公子|超神机械师|星战|机动风暴|界王|进化危机|重生|重活了|斩神|官场|玄幻|仙侠|武侠"),
    ("悬疑盗墓推理", r"盗墓笔记|鬼吹灯|藏海花|沙海|极海听雷|法医秦明|白夜行|东野圭吾|沉默的巡游|怨气撞铃|七根凶简|半妖司藤|司藤|阿加莎|福尔摩斯|狄仁杰|悬疑|推理|同名同姓受害者协会|长长的回廊"),
    ("心理学自助", r"心理学|微反应|微表情|自控力|蛤蟆先生|被讨厌的勇气|怀斯曼|乌合之众|底层逻辑|你当像鸟|思考，快与慢|影响力|自我|焦虑|情绪|治愈|心理"),
    ("历史社科", r"历史|秦汉|王朝|帝国|地中海|佩拉宫|春之祭|劳伦斯|人类简史|全球通史|万历十五年|曾国藩|毛泽东|毛选|资本论|传统文化|中国文化|萨申卡|人类|文明|政治"),
    ("经典文学", r"小王子|围城|红楼梦|百年孤独|余华|莫言|繁花|平凡的世界|窄门|金瓶梅|世界文学|村上春树|文学|龙族|哈利波特|甄嬛|马伯庸|长安的荔枝|Mango|小屁孩|金庸|鲁迅|沈从文|老舍|张爱玲|贾平凹|路遥|刘慈欣"),
    ("科幻", r"三体|沙丘|科幻"),
    ("商业财会", r"会计|MBA|市场营销|管理|商业|财务|经济|富爸爸|会计准则|经营管理|管理学"),
    ("学习考证", r"俄语|网络工程师|初中|题库|教程|注册会计师|考试|词汇"),
]
ADULT_WORDS = re.compile(
    r"（略）|绿帽|调教|淫|偷香|艳情|欲望传说|女神攻略|出卖女神|如影逐形|性能力|八改版|"
    r"九流术士|娱乐春秋|邪门歪道系统|色无戒|情妇|高H|NP"
)
# 不适合公开的类别：不出现在任何输出（标签、数量、画像）里。
HIDDEN_CATEGORIES = {"（内容略）"}
# 亲友闲聊推荐时不放进清单的极端词；其它（略）由 ADULT_WORDS 过滤。
HOT_BANNED = re.compile(
    r"杂志|周刊|半月刊|增刊|月刊|年鉴|资料|教材|习题|指南|入门|教程|手册|百科|词典|字典|"
    r"语法|速成|题集|题库|真题|模拟|词汇|讲义|大纲|写作|文秘|申论|面试|高考|中考|初中|"
    r"小学|高中|大学|教研|教学|备课|练习|试卷|同步|必修|选修|四级|六级|套装|全集|大全集|"
    r"合集|全\d+[册部卷种]|共\d+[册部卷种]|小说集|作品集|精选集|文集|读库|书系|丛书|期刊|"
    r"日报|专刊|精选|文史资料|目录|评论|系列|大全|三部曲|年鉴|文集"
)
# Z-Recommend 中动辄几十册的大部头，日常购买门槛高，先从简。
BIG_BOX = re.compile(r"大全集|全\d+[册部卷种]|共\d+[册部卷种]|套装共|全\d+部")

# 线上书库画像 -> 用于排序的偏好家族
FAMILY_OF_CATEGORY = {
    "男频网文": "webnovel",
    "无限流惊悚": "webnovel",
    "（内容略）": "webnovel",
    "悬疑盗墓推理": "suspense",
    "心理学自助": "psychology",
    "历史社科": "history",
    "经典文学": "literature",
    "科幻": "scifi",
    "商业财会": "business",
    "学习考证": "learning",
}
# 书库实际占比 + Z-Recommend 里大量盗墓/盗墓悬疑带来的上调
INTEREST_WEIGHTS = {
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

HOT_QUERIES = ["玄幻", "无限流", "悬疑", "官场", "历史", "商业"]
HOT_ALLOWED = {
    "玄幻": {"男频网文"},
    "无限流": {"无限流惊悚"},
    "悬疑": {"悬疑盗墓推理"},
    "官场": {"男频网文"},
    "历史": {"历史社科"},
    "商业": {"商业财会"},
}
AUTHOR_HINTS = {
    "剑来": "烽火戏诸侯",
    "我在无限游戏里封神": "壶鱼辣椒",
    "万有引力": "骑鲸南去",
    "欢迎进入梦魇直播间": "桑沃",
    "最后的狄仁杰": "唐隐",
    "长长的回廊": "东野圭吾",
    "侯卫东官场笔记": "小桥老树",
    "认识商业": "威廉·尼克尔斯",
    "历史的荣耀": "张明扬",
}

# 豆瓣公开榜单
DOUBAN_SECTIONS = [
    ("全部", "https://book.douban.com/chart"),
    ("历史文化", "https://book.douban.com/chart?subcat=history"),
    ("社会纪实", "https://book.douban.com/chart?subcat=social"),
    ("小说", "https://book.douban.com/chart?subcat=novel"),
    ("文学", "https://book.douban.com/chart?subcat=literary"),
]
DOUBAN_TAGS = ["心理学", "历史", "中国史", "小说", "推理", "文学"]
# 豆瓣分类/标签 -> 偏好家族
DOUBAN_FAMILY = {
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
EDITIONS = [
    "出版精校版", "校对版全本", "珍藏八改版", "精校版", "校对版", "全本", "全集",
    "套装", "番外", "最新版", "完结", "修订版", "新版", "珍藏版",
]
COLLECTION_AUTHORS = {"余华", "东野圭吾", "莫言", "马伯庸", "法医秦明"}


def now() -> datetime:
    return datetime.now()


def clamp(value: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return max(lo, min(hi, value))


def clean_text(text) -> str:
    return re.sub(r"\s+", " ", str(text or "").strip())


def primary_category(text: str) -> str:
    for name, pattern in RULES:
        if re.search(pattern, text or "", re.I):
            return name
    return "其他"


def family_of(category: str) -> str:
    return FAMILY_OF_CATEGORY.get(category, "other")


def category_from_tags(tags: list[str], sections: list[str] | None = None) -> str:
    for raw in [*(sections or []), *tags]:
        key = str(raw or "").removeprefix("标签·")
        if key in DOUBAN_FAMILY:
            family = DOUBAN_FAMILY[key]
            return {
                "webnovel": "男频网文", "suspense": "悬疑盗墓推理", "psychology": "心理学自助",
                "history": "历史社科", "literature": "经典文学", "business": "商业财会",
            }.get(family, "其他")
    return "其他"


def category_from_douban(item: dict) -> str:
    cat = category_from_tags(item.get("tags", []), item.get("sections", []))
    if cat != "其他":
        return cat
    return primary_category(" ".join([item.get("title", ""), item.get("abstract", "")]))


def display_title(title: str) -> str:
    """去掉电商式括号卖点，只保留书名主体。"""
    text = clean_text(title)
    text = re.split(r"[（(]", text, maxsplit=1)[0].strip()
    text = re.split(r"\s+=\s+|\s+:\s+", text, maxsplit=1)[0].strip()
    return text or clean_text(title)


def core_key(title: str) -> str:
    """标题归一化，用于把不同版本/册数识别为同一本书。"""
    text = str(title or "")
    text = re.sub(r"[（(【\[].*?[）)】\]]", "", text)
    text = re.sub(r"\d+\s*[-~–—至到]\s*\d+", "", text)
    text = re.split(r"\s+=\s+|\s+:\s+", text)[0]
    text = re.sub(r"[\s\-_—–·•:：,，.。!！?？'\"“”《》/\\|]+", "", text).lower()
    for word in sorted(EDITIONS, key=len, reverse=True):
        text = text.replace(word.lower(), "")
    text = re.sub(r"第[一二三四五六七八九十百零两0-9]+[卷册部集]", "", text)
    return text


def clean_author(author: str) -> str:
    text = clean_text(author)
    text = re.sub(r"\[.*?\]", "", text).strip()
    text = text.split(";")[0].strip()
    return text[:60]


def is_explicit_adult(title: str) -> bool:
    return bool(ADULT_WORDS.search(title or ""))


# ---------------------------------------------------------------- 网络读取

def get(url: str, timeout: float = 18.0) -> str:
    req = urllib.request.Request(url, headers={
        "User-Agent": UA,
        "Accept-Language": "zh-CN,zh;q=0.9",
        "Accept": "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
    })
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        raw = resp.read()
    for encoding in ("utf-8", "gb18030"):
        try:
            return raw.decode(encoding)
        except UnicodeDecodeError:
            continue
    return raw.decode("utf-8", "replace")


def fetch_json(path: Path, fallback):
    try:
        return json.loads(path.read_text("utf-8"))
    except Exception:
        return fallback


# ---------------------------------------------------------------- 线上书库

def owned_keys(online: dict) -> set[str]:
    keys: set[str] = set()
    for item in [*online.get("library", []), *online.get("downloads", [])]:
        title = str(item.get("title", ""))
        key = core_key(title)
        if key:
            keys.add(key)
        # 识别“毛泽东选集（1-7卷…）”这类同一套装的不同写法
        root = re.split(r"[:：]", clean_text(title))[0]
        root_key = core_key(root)
        if len(root_key) >= 3:
            keys.add(root_key)
    keys.update({"毛泽东选集", "毛选"})  # 本书库已含
    return keys


def is_owned(title: str, owned: set[str]) -> bool:
    key = core_key(title)
    if not key:
        return True
    if key in owned:
        return True
    for other in owned:
        if len(other) >= 3 and (other in key or key in other):
            return True
    return False


def build_online_profile(online: dict) -> dict:
    counts = Counter(primary_category(item.get("title", "")) for item in online.get("library", []))
    total = max(1, sum(counts.values()))
    groups = Counter()
    for cat, n in counts.items():
        groups[family_of(cat)] += n
    return {"counts": dict(counts), "groups": dict(groups), "total": total}


def family_weight(category: str) -> float:
    return INTEREST_WEIGHTS.get(family_of(category), 0.02) / MAX_WEIGHT


def build_online_candidates(online: dict, owned: set[str] | None = None) -> tuple[list[dict], list[dict], list[dict]]:
    if owned is None:
        owned = owned_keys(online)
    zrec, zhot, douban = [], [], []

    seen_rec: set[str] = set()
    for rank, item in enumerate(online.get("zrecommend", [])):
        raw_title = clean_text(item.get("title", ""))
        if not raw_title or is_explicit_adult(raw_title):
            continue
        if is_owned(raw_title, owned) or BIG_BOX.search(raw_title):
            continue
        key = core_key(raw_title)
        if not key or key in seen_rec:
            continue
        cat = primary_category(raw_title)
        if cat == "其他":
            continue
        seen_rec.add(key)
        author = clean_author(item.get("author", "")) or AUTHOR_HINTS.get(display_title(raw_title), "")
        score = 3.0 + 2.1 * family_weight(cat)
        zrec.append({
            "title": display_title(raw_title), "raw_title": raw_title, "author": author,
            "source": "zrec", "source_label": "Z-推荐", "category": cat,
            "family": family_of(cat), "score": round(score, 3), "key": key,
            "rec_rank": rank, "rating": 0.0, "votes": 0,
            "note": f"Z-Recommend 按你的账号算出的新书；对口方向：{cat}",
        })

    known_authors = {
        clean_author(item.get("author", ""))
        for item in online.get("zrecommend", [])
        if clean_author(item.get("author", ""))
    }
    seen_hot: set[str] = set()
    for query in HOT_QUERIES:
        for raw_rank, item in enumerate(online.get("zlib_hot_queries", {}).get(query, []), 1):
            if raw_rank > 10:
                break
            raw_title = clean_text(item.get("title", ""))
            title = display_title(raw_title)
            if not title or is_explicit_adult(raw_title):
                continue
            if str(item.get("language", "")).lower() not in ("chinese", "zh", "中文"):
                continue
            rating = float(item.get("rating") or 0)
            if rating < 4.5:
                continue
            if is_owned(raw_title, owned) or HOT_BANNED.search(title) or len(title) > 38:
                continue
            if clean_author(item.get("author", "")) and any(a in clean_author(item.get("author", "")) for a in COLLECTION_AUTHORS):
                continue
            cat = primary_category(raw_title)
            if cat not in HOT_ALLOWED.get(query, set()):
                continue
            key = core_key(raw_title)
            if not key or key in seen_hot or key in seen_rec:
                continue
            seen_hot.add(key)
            author = clean_author(item.get("author", "")) or AUTHOR_HINTS.get(title, "")
            rank_bonus = max(0.0, 0.45 - 0.025 * (raw_rank - 1))
            author_bonus = 0.08 if author and author in known_authors else 0.0
            score = (3.3 + 2.1 * family_weight(cat) + rank_bonus
                     + (0.15 if rating >= 4.9 else 0.0) + author_bonus)
            zhot.append({
                "title": title, "raw_title": raw_title, "author": author,
                "source": "zhot", "source_label": f"Z-热门·{query}", "category": cat,
                "family": family_of(cat), "score": round(score, 3), "key": key,
                "rec_rank": raw_rank, "rating": rating, "votes": 0,
                "note": f"Z-Library 搜索「{query}」按热度排第 {raw_rank}；对口方向：{cat}",
            })

    # 同一本书可能在不同搜索词下出现多次；保留更高分的版本
    hot_by_key: dict[str, dict] = {}
    for item in zhot:
        if item["key"] not in hot_by_key or item["score"] > hot_by_key[item["key"]]["score"]:
            hot_by_key[item["key"]] = item
    zhot = sorted(hot_by_key.values(), key=lambda x: (-x["score"], x["rec_rank"], x["title"]))
    return zrec, zhot, douban


# ---------------------------------------------------------------- 豆瓣

def parse_douban_chart(html: str, section: str) -> list[dict]:
    items = []
    for block in re.split(r'<li class="media clearfix">', html)[1:]:
        m = re.search(r'<h2 class="clearfix">\s*<a[^>]*href="([^"]+)"[^>]*>(.*?)</a>', block, re.S)
        if not m:
            continue
        url, title = m.group(1), clean_text(re.sub(r"<[^>]+>", "", m.group(2)))
        m_abs = re.search(r'<p class="subject-abstract color-gray">(.*?)</p>', block, re.S)
        abstract = clean_text(re.sub(r"<[^>]+>", "", m_abs.group(1))) if m_abs else ""
        m_rating = re.search(r'<span class="font-small fleft">\s*([\d.]+)\s*</span>', block)
        rating = float(m_rating.group(1)) if m_rating else 0.0
        m_votes = re.search(r'\((\d+)人评价\)', block)
        votes = int(m_votes.group(1)) if m_votes else 0
        tags, streak = [], 0
        for raw_tag in re.findall(r'<span class="tag">(.*?)</span>', block, re.S):
            tag = clean_text(re.sub(r"<[^>]+>", "", raw_tag))
            sm = re.match(r"连续上榜(\d+)个月", tag)
            if sm:
                streak = max(streak, int(sm.group(1)))
            elif tag:
                tags.append(tag)
        if title:
            items.append({
                "title": title, "url": url, "abstract": abstract, "rating": rating,
                "votes": votes, "tags": list(dict.fromkeys(tags)), "streak": streak,
                "sections": [section], "source": "douban",
            })
    return items


def parse_douban_tag(html: str, tag: str) -> list[dict]:
    items = []
    for block in re.split(r'<li class="subject-item">', html)[1:]:
        m = re.search(r'<h2>\s*<a href="([^"]+)"[^>]*>(.*?)</a>', block, re.S)
        if not m:
            continue
        title = clean_text(re.sub(r"<[^>]+>", " ", m.group(2)))
        title = re.split(r"\s:\s", title)[0].strip()
        m_pub = re.search(r'<div class="pub">(.*?)</div>', block, re.S)
        abstract = clean_text(re.sub(r"<[^>]+>", "", m_pub.group(1))) if m_pub else ""
        m_rating = re.search(r'<span class="rating_nums">\s*([\d.]+)\s*</span>', block)
        rating = float(m_rating.group(1)) if m_rating else 0.0
        m_votes = re.search(r'\((\d+)人评价\)', block)
        votes = int(m_votes.group(1)) if m_votes else 0
        if title:
            items.append({
                "title": title, "url": m.group(1), "abstract": abstract, "rating": rating,
                "votes": votes, "tags": [tag], "streak": 0,
                "sections": [f"标签·{tag}"], "source": "douban",
            })
    return items


def fetch_douban_pool() -> list[dict]:
    pool: list[dict] = []
    for section, url in DOUBAN_SECTIONS:
        try:
            pool.extend(parse_douban_chart(get(url), section))
        except Exception as exc:
            print(f"[warn] 豆瓣榜单 {section} 抓取失败：{exc}", file=sys.stderr)
        time.sleep(0.5)
    for tag in DOUBAN_TAGS:
        try:
            pool.extend(parse_douban_tag(get("https://book.douban.com/tag/" + urllib.parse.quote(tag)), tag))
        except Exception as exc:
            print(f"[warn] 豆瓣标签 {tag} 抓取失败：{exc}", file=sys.stderr)
        time.sleep(0.6)
    merged: dict[str, dict] = {}
    for item in pool:
        key = core_key(item["title"])
        if not key:
            continue
        cur = merged.get(key)
        if cur is None:
            merged[key] = item
            continue
        cur["tags"] = list(dict.fromkeys(cur["tags"] + item["tags"]))
        cur["sections"] = list(dict.fromkeys(cur["sections"] + item["sections"]))
        cur["streak"] = max(cur.get("streak", 0), item.get("streak", 0))
        cur["votes"] = max(cur["votes"], item["votes"])
        cur["rating"] = max(cur["rating"], item["rating"])
        if len(item.get("abstract") or "") > len(cur.get("abstract") or ""):
            cur["abstract"] = item["abstract"]
    return list(merged.values())


def published_year(item: dict) -> int:
    text = item.get("abstract") or ""
    years = [int(y) for y in re.findall(r"(19[5-9]\d|20[0-4]\d)", text)]
    return max(years) if years else 0


def build_douban_candidates(pool: list[dict], owned: set[str], current_year: int) -> list[dict]:
    out = []
    for item in pool:
        title = clean_text(item.get("title", ""))
        key = core_key(title)
        if not key or is_owned(title, owned):
            continue
        rating = float(item.get("rating") or 0)
        votes = int(item.get("votes") or 0)
        if rating < 8.0 or votes < 200:
            continue
        cat = category_from_douban(item)
        family = family_of(cat)
        if family == "other":
            continue
        quality = clamp((rating - 7.0) / 2.0)
        heat = clamp(math.log10(max(votes, 1)) / 4.5)
        year = published_year(item)
        recency = clamp((year - 2012) / max(1, current_year - 2012)) if year else 0.0
        steady = clamp(item.get("streak", 0) / 4.0) * 0.15
        score = 2.0 + 1.6 * family_weight(cat) + 1.2 * quality + 0.8 * heat + 0.6 * recency + steady
        note_bits = []
        if item.get("sections"):
            sec = [s for s in item["sections"] if s != "全部"]
            if sec:
                note_bits.append("豆瓣" + "、".join(sec[:2]))
        if rating:
            note_bits.append(f"★{rating:.1f}（{votes}人评价）")
        if item.get("streak", 0) >= 2:
            note_bits.append(f"连续上榜 {item['streak']} 个月")
        out.append({
            "title": title, "raw_title": title, "author": "", "url": item.get("url", ""),
            "abstract": item.get("abstract", ""), "source": "douban", "source_label": "豆瓣热榜",
            "category": cat, "family": family, "score": round(score, 3), "key": key,
            "rating": rating, "votes": votes, "tags": item.get("tags", []),
            "note": "；".join(note_bits) or f"豆瓣热榜；对口方向：{cat}",
        })
    return out


# ---------------------------------------------------------------- 选择与历史

def update_history(history: dict, chosen: list[dict], day: str) -> None:
    today = date.fromisoformat(day)
    pruned = {}
    for key, dates in history.items():
        kept = []
        for raw in dates if isinstance(dates, list) else []:
            try:
                d = date.fromisoformat(raw)
            except Exception:
                continue
            # 同一天重跑时，用本次结果整体替换当天记录；不要留下试跑时的旧条目
            if raw != day and 0 <= (today - d).days <= 45:
                kept.append(raw)
        if kept:
            pruned[key] = kept
    for item in chosen:
        key = item["key"]
        dates = pruned.setdefault(key, [])
        if day not in dates:
            dates.append(day)
    HISTORY_FILE.write_text(json.dumps({
        "updated": day,
        "picks": {k: sorted(v) for k, v in sorted(pruned.items())},
    }, ensure_ascii=False, indent=1), "utf-8")


def recency_penalty(key: str, history: dict, day: str) -> float:
    today = date.fromisoformat(day)
    recent = []
    for raw in history.get(key, []):
        try:
            delta = (today - date.fromisoformat(raw)).days
        except Exception:
            continue
        if 0 < delta <= 21:
            recent.append(delta)
    if not recent:
        return 0.0
    d = min(recent)
    if d <= 1:
        return 3.0
    if d <= 3:
        return 2.4
    if d <= 7:
        return 1.6
    if d <= 14:
        return 0.6
    return 0.25


def adjusted_score(item: dict, day: str, history: dict) -> float:
    # 热门搜索的前两名要稳定；推荐和豆瓣在接近分数之间每天小轮换
    if item["source"] == "zhot":
        jitter = 0.0
    else:
        rng = random.Random(f"{day}|{item['source']}|{item['key']}")
        jitter = rng.uniform(-0.05, 0.05)
    return item["score"] + jitter - recency_penalty(item["key"], history, day)


# ---------------------------------------------------------------- Z-Library 直达

# bookdoor 服务（每 6 小时同步官方出口）最近验证的入口状态，两份副本都试。
BOOKDOOR_STATE_PATHS = [
    BASE_DIR.parent / "bookdoor" / "cache" / "state.json",
    Path.home() / "Library" / "Application Support" / "ZLibraryDoor" / "cache" / "state.json",
]
ZLIB_DEFAULT_BASE = "https://z-lib.by"


def resolve_zlib_base(config: dict) -> str:
    """返回当前可用的 Z-Library 首页地址（不带尾部斜杠）。

    优先用 config.json 显式指定的 zlib_base；否则读 bookdoor 最近验证通过的
    主入口（z-lib.by 等官方域名会变动，bookdoor 每 6 小时用官方出口同步一次）；
    都不可用时退回内置默认值。
    """
    explicit = str((config or {}).get("zlib_base") or "").strip()
    if explicit:
        return explicit.rstrip("/")
    for state_path in BOOKDOOR_STATE_PATHS:
        try:
            state = json.loads(state_path.read_text("utf-8"))
        except Exception:
            continue
        domain = str(state.get("primary") or state.get("last_good") or "").strip()
        if not domain:
            continue
        if domain.startswith("http"):
            return domain.rstrip("/")
        return f"https://{domain}"
    return ZLIB_DEFAULT_BASE


def zlib_search_url(title: str, zlib_base: str) -> str:
    """每日书单点开即打开的 Z-Library 搜索地址：{最新入口}/s/{书名编码}?"""
    return f"{zlib_base.rstrip('/')}/s/{urllib.parse.quote(title, safe='')}?"


def choose_daily(zrec: list[dict], zhot: list[dict], douban: list[dict],
                 history: dict, day: str, want: int = 10) -> list[dict]:
    pools = {"zhot": zhot, "zrec": zrec, "douban": douban}
    for source, items in pools.items():
        items.sort(key=lambda x: (-adjusted_score(x, day, history), x.get("rec_rank", 999), x["title"]))
    chosen: list[dict] = []
    chosen_keys: set[str] = set()
    picked_by_source = Counter()

    def take(item: dict) -> None:
        chosen.append(item)
        chosen_keys.add(item["key"])
        picked_by_source[item["source"]] += 1

    # Z-Library 中文热门搜索：2 本
    for item in zhot:
        if picked_by_source["zhot"] >= 2:
            break
        if item["key"] not in chosen_keys:
            take(item)
    # Z-Recommend：5 本，其中同一大类最多 4 本
    fam_counts = Counter()
    for item in zrec:
        if picked_by_source["zrec"] >= 5:
            break
        if item["key"] in chosen_keys:
            continue
        if fam_counts[item["family"]] >= 4:
            continue
        take(item)
        fam_counts[item["family"]] += 1
    # 豆瓣：3 本，先保证每个偏好方向各来一本，再补齐
    douban_fams = Counter()
    for item in douban:
        if picked_by_source["douban"] >= 3:
            break
        if item["key"] in chosen_keys or douban_fams[item["family"]] >= 1:
            continue
        take(item)
        douban_fams[item["family"]] += 1
    if picked_by_source["douban"] < 3:
        for item in douban:
            if picked_by_source["douban"] >= 3:
                break
            if item["key"] not in chosen_keys:
                take(item)
                douban_fams[item["family"]] += 1
    # 万一某个来源不够，按统一调整后的分数补满
    rest = sorted([*zhot, *zrec, *douban],
                  key=lambda x: (-adjusted_score(x, day, history), x.get("rec_rank", 999), x["title"]))
    for item in rest:
        if len(chosen) >= want:
            break
        if item["key"] not in chosen_keys:
            take(item)
    return chosen[:want]


# ---------------------------------------------------------------- 输出

def buy_links(item: dict, zlib_base: str) -> list[tuple[str, str]]:
    query = urllib.parse.quote(item["title"])
    links = [("Z-Library", zlib_search_url(item["title"], zlib_base))]
    if item.get("url"):
        links.append(("豆瓣", item["url"]))
    else:
        links.append(("豆瓣搜", f"https://search.douban.com/book/subject_search?search_text={query}"))
    links.extend([
        ("京东搜", f"https://search.jd.com/Search?keyword={query}"),
        ("当当搜", f"https://search.dangdang.com/?key={query}"),
        ("多抓鱼", f"https://www.duozhuayu.com/search/book/{query}"),
    ])
    return links


def profile_line(online_profile: dict) -> str:
    g = online_profile["groups"]
    counts = online_profile["counts"]
    total = max(1, online_profile["total"])
    # 公开画像：从总数里去掉不适合公开的类别（如（内容略））
    webnovel_public = g.get("webnovel", 0) - sum(
        n for cat, n in counts.items() if cat in HIDDEN_CATEGORIES
    )
    return (
        f"线上书库 {total} 条记录：男频爽文/无限流 {webnovel_public} 本、"
        f"经典文学+悬疑 {g.get('literature', 0) + g.get('suspense', 0)} 本、"
        f"心理学 {g.get('psychology', 0)} 本、历史社科 {g.get('history', 0)} 本、"
        f"财会与学习 {g.get('business', 0) + g.get('learning', 0)} 本、科幻 {g.get('scifi', 0)} 本。"
    )


def render_markdown(books: list[dict], online_profile: dict, day: str, zlib_base: str) -> str:
    lines = [f"# 今日书单 · {day}", "", profile_line(online_profile), ""]
    for idx, item in enumerate(books, 1):
        meta = item.get("author") or item.get("abstract") or ""
        lines.append(f"## {idx}. 《{item['title']}》")
        if meta:
            lines.append(meta)
        extra = f" · {item['note']}" if item.get("note") else ""
        lines.append(f"_{item['source_label']}{extra}_")
        lines.append(" · ".join(f"[{name}]({url})" for name, url in buy_links(item, zlib_base)))
        lines.append("")
    lines.append("---")
    lines.append("来源：Z-Library Z-Recommend（按你的口味算的新书）、Z-Library 中文热门搜索、豆瓣公开热榜；已去掉线上书库和下载记录里已有的书。只看与购买参考，不下载。")
    return "\n".join(lines)


def render_html(books: list[dict], online_profile: dict, day: str, zlib_base: str) -> str:
    quota_js = """<script>
(function () {
  var note = document.getElementById('quota-note');
  var items = Array.prototype.slice.call(document.querySelectorAll('#books > li'));
  var total = items.length;
  function showItems(n) {
    items.forEach(function (li, i) { li.classList.toggle('quota-hidden', i >= n); });
  }
  function say(msg, cls) { note.textContent = msg; note.className = 'quota-note' + (cls ? ' ' + cls : ''); }
  var url = (location.protocol === 'file:') ? 'http://127.0.0.1:8766/quota' : '/quota';
  fetch(url + '?t=' + Date.now(), {cache: 'no-store'})
    .then(function (r) { if (!r.ok) throw new Error('HTTP ' + r.status); return r.json(); })
    .then(function (d) {
      if (!d || !d.ok) throw new Error((d && d.error) || '额度读取失败');
      var remaining = Math.max(0, Number(d.remaining) || 0);
      var show = Math.min(total, remaining);
      showItems(show);
      var suffix = d.reset_text ? '（' + d.reset_text + '）' : '';
      if (show === 0) {
        say('今日剩余下载额度 0/' + d.limit + '（已用 ' + d.used + '/' + d.limit + '）。今天不推荐新书，等额度重置后再来打开我。' + suffix, 'empty');
        document.title = '今日书单 · 今日下载额度已用完';
      } else if (show < total) {
        say('当前剩余下载额度 ' + remaining + '/' + d.limit + '（已用 ' + d.used + '）。按你的额度先推荐 ' + show + ' 本，其余 ' + (total - show) + ' 本暂时收起。' + suffix, 'ok');
        document.title = '今日书单 · 按剩余额度推荐 ' + show + ' 本';
      } else {
        say('当前剩余下载额度 ' + remaining + '/' + d.limit + '，今日推荐 ' + show + ' 本。' + suffix, 'ok');
      }
    })
    .catch(function (err) {
      say('暂时读不到剩余下载额度（' + err.message + '），先显示全部 ' + total + ' 本备选；刷新可重试。', '');
    });
})();
</script>"""
    download_js = """<script>
(function () {
  var SERVICE = 'http://127.0.0.1:8766';
  var MAX_TITLES = 10;
  var POLL_MS = 1500;
  var ui = {
    busy: false, jobId: '', polling: null, current: [], started: [],
    all: document.getElementById('pick-all'),
    invert: document.getElementById('pick-invert'),
    count: document.getElementById('pick-count'),
    action: document.getElementById('pick-download'),
    summary: document.getElementById('pick-summary'),
    list: document.getElementById('books')
  };
  if (!ui.all || !ui.invert || !ui.count || !ui.action || !ui.summary || !ui.list) { return; }
  var rows = Array.prototype.slice.call(ui.list.querySelectorAll('li'));
  var byTitle = {};
  rows.forEach(function (li) {
    var t = li.getAttribute('data-title') || '';
    if (t && !byTitle.hasOwnProperty(t)) { byTitle[t] = li; }
  });
  function url(path) {
    return (location.protocol === 'file:') ? SERVICE + path : path;
  }
  function visible(li) { return !li.classList.contains('quota-hidden'); }
  function box(li) { return li.querySelector('input.pick-box'); }
  function visibleRows() {
    return rows.filter(function (li) { return visible(li) && box(li); });
  }
  function checkedVisible() {
    return visibleRows().filter(function (li) { return box(li).checked; });
  }
  function badge(li) { return li.querySelector('.pick-status'); }
  function setBadge(li, text, cls) {
    var el = badge(li);
    if (!el) { return; }
    el.textContent = text || '';
    el.className = 'pick-status' + (cls ? ' ' + cls : '');
    el.title = text || '';
  }
  function clearBadges() {
    rows.forEach(function (li) { setBadge(li, '', ''); });
  }
  function say(text, cls) {
    ui.summary.textContent = text;
    ui.summary.className = 'pick-summary' + (cls ? ' ' + cls : '');
  }
  function sync() {
    var vis = visibleRows();
    var picked = vis.filter(function (li) { return box(li).checked; });
    vis.forEach(function (li) {
      var b = box(li);
      li.classList.toggle('pick-on', !!b.checked);
      b.disabled = ui.busy;
    });
    ui.all.checked = vis.length > 0 && picked.length === vis.length;
    ui.all.indeterminate = picked.length > 0 && picked.length < vis.length;
    ui.all.disabled = ui.busy || vis.length === 0;
    ui.invert.disabled = ui.busy || vis.length === 0;
    ui.count.textContent = '已选 ' + picked.length + ' 本';
    ui.action.disabled = ui.busy || picked.length === 0;
    return picked.length;
  }
  // 额度脚本是异步隐藏行的：行一旦被隐藏，立即取消勾选并同步计数。
  function purgeHidden() {
    var changed = false;
    rows.forEach(function (li) {
      if (!visible(li)) {
        var b = box(li);
        if (b && b.checked) { b.checked = false; changed = true; }
      }
    });
    return changed;
  }
  rows.forEach(function (li) {
    var b = box(li);
    if (!b) { return; }
    b.addEventListener('change', function () {
      if (ui.busy) { b.checked = false; return; }
      purgeHidden();
      sync();
    });
  });
  ui.all.addEventListener('change', function () {
    var on = ui.all.checked;
    visibleRows().forEach(function (li) { box(li).checked = on; });
    purgeHidden();
    sync();
  });
  ui.invert.addEventListener('click', function () {
    if (ui.busy) { return; }
    visibleRows().forEach(function (li) {
      var b = box(li);
      b.checked = !b.checked;
    });
    purgeHidden();
    sync();
  });
  if (window.MutationObserver) {
    new MutationObserver(function () {
      if (purgeHidden()) { sync(); }
    }).observe(ui.list, {attributes: true, attributeFilter: ['class'], subtree: true});
  }
  function setBusy(on, label) {
    ui.busy = on;
    if (on) {
      ui.action.textContent = label || '准备下载…';
    } else {
      ui.action.textContent = '下载选中';
    }
    sync();
  }
  function markDownloading() {
    var pending = ui.current.filter(function (t) { return ui.started.indexOf(t) < 0; });
    if (!pending.length) { return; }
    var title = pending[0];
    ui.started.push(title);
    var li = byTitle[title];
    if (li) { setBadge(li, '下载中…', 'pick-run'); }
  }
  function applyStatus(data) {
    var results = (data && data.results) || [];
    var finished = (typeof data.finished === 'number') ? data.finished : results.length;
    ui.current.forEach(function (title) {
      if (ui.started.indexOf(title) < 0) { ui.started.push(title); }
    });
    results.forEach(function (r) {
      var li = byTitle[r.title];
      if (!li) { return; }
      if (r.ok) {
        var ext = r.ext || 'epub';
        setBadge(li, '已保存 · ' + ext + (r.rating ? ' ★' + r.rating : ''), 'pick-ok');
        li.setAttribute('title', r.file ? String(r.file) : '');
      } else {
        setBadge(li, '失败：' + (r.error || '未知错误'), 'pick-err');
      }
    });
    if (data && data.state === 'running') {
      if (finished < ui.current.length) { markDownloading(); }
      var left = Math.max(0, ui.current.length - finished);
      setBusy(true, '下载中 ' + Math.min(finished, ui.current.length) + '/' + ui.current.length +
        (left ? '（剩 ' + left + ' 本）' : ''));
    }
  }
  function networkError(err) {
    setBusy(false);
    clearInterval(ui.polling);
    ui.polling = null;
    clearBadges();
    ui.current = [];
    ui.started = [];
    say('连不上本地下载服务 ' + SERVICE + '（' + err.message + '）。请先在本机启动该服务，再点「下载选中」重试。', 'pick-err');
  }
  function finish(data) {
    clearInterval(ui.polling);
    ui.polling = null;
    setBusy(false);
    var results = (data && data.results) || [];
    var ok = [], bad = [];
    ui.current.forEach(function (title) {
      var hit = null;
      results.forEach(function (r) { if (r && r.title === title) { hit = r; } });
      if (!hit) {
        bad.push({title: title, error: '没有返回结果'});
        var miss = byTitle[title];
        if (miss) { setBadge(miss, '失败：没有返回结果', 'pick-err'); }
      } else if (hit.ok) {
        ok.push(hit);
      } else {
        bad.push({title: title, error: hit.error || '下载失败'});
        var li = byTitle[title];
        if (li) { setBadge(li, '失败：' + (hit.error || '下载失败'), 'pick-err'); }
      }
    });
    var parts = [];
    parts.push('成功 ' + ok.length + ' 本' + (bad.length ? '，失败 ' + bad.length + ' 本' : '') + '。');
    parts.push('文件已保存到 ~/Downloads。');
    if (ok.length) {
      parts.push('成功：' + ok.map(function (r) {
        return r.title + (r.ext ? '（' + r.ext + (r.rating ? ' ★' + r.rating : '') + '）' : '');
      }).join('、') + '。');
    }
    if (bad.length) {
      parts.push('失败：' + bad.map(function (b) { return b.title + '（' + b.error + '）'; }).join('；') + '。');
    }
    if (data && data.state === 'failed' && data.error) {
      parts.push('任务中断：' + data.error + '。');
    }
    if (data && data.state === 'failed') {
      say(parts.join(' '), 'pick-err');
    } else if (bad.length) {
      say(parts.join(' '), 'pick-warn');
    } else {
      say(parts.join(' '), 'pick-ok');
    }
    ui.current = [];
    ui.started = [];
    try {
      window.dispatchEvent(new CustomEvent('books-download-finished', {detail: {ok: ok.length, failed: bad.length}}));
    } catch (e) {}
  }
  function poll() {
    if (!ui.jobId) { return; }
    fetch(url('/download/status?job_id=' + encodeURIComponent(ui.jobId)), {cache: 'no-store'})
      .then(function (r) {
        return r.json().then(function (d) { return {status: r.status, data: d}; });
      })
      .then(function (res) {
        var d = res.data || {};
        if (!d.ok) {
          clearInterval(ui.polling);
          ui.polling = null;
          setBusy(false);
          clearBadges();
          ui.current = [];
          ui.started = [];
          say('下载状态读取失败：' + (d.error || ('HTTP ' + res.status)) + '。', 'pick-err');
          return;
        }
        if (d.state === 'running') {
          applyStatus(d);
          return;
        }
        applyStatus(d);
        finish(d);
      })
      .catch(networkError);
  }
  function startJob() {
    if (ui.busy) { return; }
    purgeHidden();
    var picked = checkedVisible();
    var titles = [];
    picked.forEach(function (li) {
      var t = li.getAttribute('data-title') || '';
      if (t && titles.indexOf(t) < 0) { titles.push(t); }
    });
    if (!titles.length) { say('还没有勾选任何书。', ''); return; }
    if (titles.length > MAX_TITLES) {
      say('一次最多下载 ' + MAX_TITLES + ' 本，当前选了 ' + titles.length + ' 本，请取消一些再试。', 'pick-warn');
      return;
    }
    ui.jobId = '';
    ui.current = titles;
    ui.started = [];
    clearBadges();
    setBusy(true, '准备下载…');
    say('正在提交 ' + titles.length + ' 本到本地下载服务…', '');
    titles.forEach(function (t) {
      var li = byTitle[t];
      if (li) { setBadge(li, '等待中', 'pick-wait'); }
    });
    var payload = {titles: titles};
    fetch(url('/download'), {
      method: 'POST',
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(payload)
    })
      .then(function (r) {
        return r.json().then(function (d) { return {status: r.status, data: d}; });
      })
      .then(function (res) {
        var d = res.data || {};
        if (res.status !== 200 || !d.ok || !d.job_id) {
          setBusy(false);
          var msg = d.error || ('本地服务拒绝了这次下载（HTTP ' + res.status + '）。');
          say(msg, 'pick-err');
          titles.forEach(function (t) {
            var li = byTitle[t];
            if (li) { setBadge(li, '未开始', 'pick-err'); }
          });
          return;
        }
        ui.jobId = d.job_id;
        markDownloading();
        if (d.remaining !== undefined && d.remaining !== null) {
          say('任务已开始：' + (d.total || titles.length) + ' 本，剩余额度 ' + d.remaining + ' 本。正在下载…', '');
        } else {
          say('任务已开始：' + (d.total || titles.length) + ' 本，正在下载…', '');
        }
        ui.polling = setInterval(poll, POLL_MS);
        poll();
      })
      .catch(networkError);
  }
  ui.action.addEventListener('click', startJob);
  sync();
})();
</script>"""
    rows = []
    for idx, item in enumerate(books, 1):
        meta = item.get("author") or item.get("abstract") or ""
        tags = ""
        if item.get("source") == "douban" and item.get("rating"):
            tags = f'<span class="rating">★ {item["rating"]:.1f} · {item["votes"]} 人评价</span>'
        all_links = buy_links(item, zlib_base)
        z_name, z_url = all_links[0]
        zlink = f'<a class="zl" href="{z_url}" target="_blank" rel="noopener">{z_name} 直达</a>'
        buys = " ".join(
            f'<a href="{url}" target="_blank" rel="noopener">{name}</a>'
            for name, url in all_links[1:]
        )
        note = item.get("note") or ""
        if note and item.get("source") == "douban":
            # 豆瓣的评分已单独展示，注释里保留来源/上榜信息
            note = "；".join(x for x in note.split("；") if not x.startswith("★"))
        # data-title 是纯书名（不带《》），下载脚本据此和服务端对齐结果
        plain_title = html_escape(str(item["title"]).replace("《", "").replace("》", "").strip())
        rows.append(f"""    <li data-title="{plain_title}">
      <label class="pick"><input class="pick-box" type="checkbox" data-title="{plain_title}" aria-label="选择《{plain_title}》"></label>
      <div class="rank">{idx:02d}</div>
      <div class="body">
        <div class="titleline"><h2><a class="zlink" href="{z_url}" target="_blank" rel="noopener">{item['title']}</a></h2><span class="source">{item['source_label']}</span><span class="pick-status" role="status"></span></div>
        <p class="meta">{tags}{('　' + meta) if meta else ''}</p>
        <p class="why">{note}</p>
        <p class="buy">{zlink}　<span class="lab">购买搜索：</span>{buys}</p>
      </div>
    </li>""")
    g = online_profile["groups"]
    counts = online_profile["counts"]
    chips = "".join(
        f'<span class="chip"><b>{name}</b> {n}</span>'
        for name, n in sorted(counts.items(), key=lambda kv: -kv[1])
        if name not in HIDDEN_CATEGORIES
    )
    return f"""<!doctype html>
<html lang="zh-CN"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>今日书单 · {day}</title>
<style>
  * {{ box-sizing: border-box; }}
  body {{ margin: 0; background: radial-gradient(900px 500px at 10% -10%, #fdf7ea, transparent 60%), #f4efe4;
    color: #25322a; font: 15px/1.75 -apple-system, "PingFang SC", sans-serif; }}
  main {{ max-width: 800px; margin: 0 auto; padding: 46px 24px 60px; }}
  .eyebrow {{ color: #a1602c; font-size: 10px; font-weight: 700; letter-spacing: .2em; }}
  h1 {{ margin: 8px 0 6px; font-family: "Songti SC", serif; font-size: clamp(30px, 5vw, 42px); }}
  .sub {{ color: #5f6b62; font-size: 13.5px; border-left: 3px solid #cfd8cb; padding-left: 12px; margin: 16px 0 18px; }}
  .profile {{ background: #fbf8f2; border: 1px solid #ded2bf; border-radius: 15px; padding: 18px 20px; margin: 0 0 30px; }}
  .profile p {{ margin: 0 0 9px; color: #6f7970; font-size: 12.5px; }}
  .chips {{ display: flex; flex-wrap: wrap; gap: 6px; }}
  .chip {{ background: #fffdf8; border: 1px solid #e1d6c4; border-radius: 999px; padding: 3px 10px; font-size: 11.5px; color: #6f7970; }}
  .chip b {{ color: #315342; font-weight: 600; }}
  ul {{ list-style: none; margin: 0; padding: 0; }}
  li {{ display: flex; gap: 16px; padding: 19px 0; border-top: 1px solid #ded2bf; }}
  .rank {{ font-family: "Songti SC", serif; font-size: 22px; color: #b9632b; min-width: 34px; }}
  .body {{ flex: 1; min-width: 0; }}
  .titleline {{ display: flex; flex-wrap: wrap; align-items: baseline; gap: 8px; }}
  h2 {{ margin: 0; font-size: 18px; line-height: 1.5; }}
  .source {{ font-size: 11px; color: #8a5a2b; background: #f6ead8; border-radius: 999px; padding: 1px 8px; white-space: nowrap; }}
  .meta {{ margin: 4px 0 4px; color: #4e5b51; font-size: 12.5px; }}
  .rating {{ color: #a24a26; font-weight: 600; }}
  .why {{ margin: 0 0 6px; color: #778178; font-size: 12.5px; }}
  .buy {{ margin: 0; font-size: 12.5px; }}
  .buy a {{ color: #1e5c46; margin-right: 12px; }}
  .buy .lab {{ color: #8a9188; }}
  .buy a.zl {{ color: #9c3d1c; font-weight: 700; border: 1px solid #d9b094; border-radius: 999px;
    padding: 1px 12px; background: #fdf1e4; margin-right: 14px; }}
  .titleline h2 a {{ color: inherit; text-decoration: none; border-bottom: 1px dashed #b9632b; }}
  .titleline h2 a:hover {{ border-bottom-style: solid; }}
  .quota-note {{ margin: 14px 0 0; padding: 10px 14px; border-radius: 10px; background: #fbf1df;
    border: 1px solid #e2c9a4; font-size: 13px; font-weight: 600; color: #7a4a21; }}
  .quota-note.ok {{ background: #eef4e8; border-color: #c8d7bd; color: #315342; }}
  .quota-note.empty {{ background: #f9e9e6; border-color: #e5c1b9; color: #9c3d1c; }}
  li.quota-hidden {{ display: none; }}
  .pickbar {{ margin: 0 0 4px; padding: 12px 14px; border: 1px solid #ded2bf; border-radius: 12px; }}
  .pickbar-row {{ display: flex; flex-wrap: wrap; align-items: center; gap: 8px 10px; }}
  .pickbar-all {{ display: inline-flex; align-items: center; gap: 5px; font-size: 12.5px; color: #4e5b51; cursor: pointer; }}
  .pickbar-all input {{ margin: 0; accent-color: #b9632b; }}
  .pickbar-btn {{ font: inherit; font-size: 12.5px; line-height: 1.4; color: #315342; background: #fffdf8;
    border: 1px solid #d6c8b1; border-radius: 999px; padding: 4px 13px; cursor: pointer; }}
  .pickbar-btn:hover:not(:disabled) {{ border-color: #b9632b; color: #9c3d1c; }}
  .pickbar-btn:disabled {{ opacity: .45; cursor: default; }}
  .pickbar-btn.primary {{ margin-left: auto; color: #fffdf8; background: #b9632b; border-color: #9c3d1c; font-weight: 700; }}
  .pickbar-btn.primary:hover:not(:disabled) {{ background: #9c3d1c; color: #fffdf8; }}
  .pickbar-btn.primary:disabled {{ opacity: .4; }}
  .pickbar-count {{ font-size: 12.5px; color: #7a4a21; }}
  .pick-summary {{ margin: 8px 0 0; font-size: 12.5px; color: #5f6b62; }}
  .pick-summary:empty {{ display: none; }}
  .pick-summary.pick-ok {{ color: #315342; }}
  .pick-summary.pick-warn {{ color: #7a4a21; }}
  .pick-summary.pick-err {{ color: #9c3d1c; font-weight: 600; }}
  .pickbar-note {{ margin: 7px 0 0; color: #8a9188; font-size: 11.5px; }}
  li.pick-on {{ background: #fdf9f1; padding-left: 10px; padding-right: 10px; border-radius: 8px; }}
  .pick {{ flex: 0 0 18px; padding-top: 4px; cursor: pointer; }}
  .pick-box {{ margin: 0; width: 15px; height: 15px; accent-color: #b9632b; cursor: pointer; }}
  .pick-box:disabled {{ cursor: default; }}
  li.quota-hidden .pick {{ display: none; }}
  .pick-status {{ font-size: 11.5px; line-height: 1.4; }}
  .pick-status.pick-wait {{ color: #8a9188; }}
  .pick-status.pick-run {{ color: #9c3d1c; }}
  .pick-status.pick-ok {{ color: #315342; font-weight: 600; }}
  .pick-status.pick-err {{ color: #9c3d1c; font-weight: 600; }}
  .foot {{ margin-top: 28px; padding-top: 14px; border-top: 1px solid #ded2bf; color: #8a9188; font-size: 11.5px; }}
</style></head>
<body><main>
  <p class="eyebrow">每日书单 · 线上书库版</p>
  <h1>{day}</h1>
  <p id="quota-note" class="quota-note">正在读取你当前的 Z-Library 剩余下载额度…</p>
  <p class="sub">按你授权的 Z-Library 线上书库 + 下载历史 + Z-Recommend 推荐算出的今日 10 本；去掉已有的书，附购买搜索入口。</p>
  <section class="profile">
    <p>线上书库 {online_profile['total']} 条记录 · 下载历史 {online_profile.get('downloads', 0)} 条 · Z-Recommend 50 条</p>
    <div class="chips">{chips}</div>
  </section>
  <section class="pickbar" aria-label="批量下载">
    <div class="pickbar-row">
      <label class="pickbar-all"><input id="pick-all" type="checkbox"> <span>全选</span></label>
      <button id="pick-invert" type="button" class="pickbar-btn">反选</button>
      <span id="pick-count" class="pickbar-count" aria-live="polite">已选 0 本</span>
      <button id="pick-download" type="button" class="pickbar-btn primary" disabled>下载选中</button>
    </div>
    <p id="pick-summary" class="pick-summary" role="status" aria-live="polite"></p>
    <p class="pickbar-note">每选中一本会消耗 1 次 Z-Library 每日下载额度，自动挑选评分最高的 epub 版本，文件保存到 ~/Downloads。</p>
  </section>
  <ul id="books">
{chr(10).join(rows)}
  </ul>
  <p class="foot">排序 = 偏好匹配 × 来源权重 + 热度/口碑；每天在分数接近的书之间轮换，并避开近几天已经出现过的书。
  数据来自 Z-Recommend、Z-Library 中文热门搜索和豆瓣公开热榜，仅供选书与正规购买参考。</p>
{quota_js}
{download_js}
</main></body></html>"""


def main() -> int:
    want = 10
    config = fetch_json(CONFIG_FILE, {})
    if isinstance(config, dict):
        want = int(config.get("count", 10))
    zlib_base = resolve_zlib_base(config if isinstance(config, dict) else {})
    day = now().strftime("%Y-%m-%d")
    OUT_DIR.mkdir(parents=True, exist_ok=True)

    online = fetch_json(ONLINE_FILE, {})
    if not isinstance(online, dict) or not online.get("library"):
        print(f"[warn] 线上书库快照不可用：{ONLINE_FILE}", file=sys.stderr)
        online = {"captured_at": "", "library": [], "downloads": [], "zrecommend": [], "zlib_hot_queries": {}}
    online_profile = build_online_profile(online)
    online_profile["downloads"] = len(online.get("downloads", []))

    # 「已有」只看 Z-Library 线上书库和下载历史（由 refresh_zlib.py 登录后刷新）。
    # 不读取任何本地书籍文件或目录。
    owned = owned_keys(online)

    zrec, zhot, _ = build_online_candidates(online, owned)

    pool = fetch_douban_pool()
    if pool:
        DOUBAN_CACHE.parent.mkdir(parents=True, exist_ok=True)
        DOUBAN_CACHE.write_text(json.dumps(pool, ensure_ascii=False, indent=1), "utf-8")
    else:
        pool = fetch_json(DOUBAN_CACHE, [])
        if pool:
            print("[info] 豆瓣本次未抓到，使用上次缓存", file=sys.stderr)
    douban = build_douban_candidates(pool, owned, now().year)

    history_data = fetch_json(HISTORY_FILE, {})
    history = history_data.get("picks", {}) if isinstance(history_data, dict) else {}
    chosen = choose_daily(zrec, zhot, douban, history, day, want=want)

    md = render_markdown(chosen, online_profile, day, zlib_base)
    html = render_html(chosen, online_profile, day, zlib_base)
    (OUT_DIR / f"{day}.md").write_text(md, "utf-8")
    (OUT_DIR / "latest.md").write_text(md, "utf-8")
    (OUT_DIR / f"{day}.html").write_text(html, "utf-8")
    (OUT_DIR / "latest.html").write_text(html, "utf-8")
    update_history(history, chosen, day)
    print(md)
    return 0 if len(chosen) == want else 1


if __name__ == "__main__":
    raise SystemExit(main())

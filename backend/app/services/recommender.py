"""每日书单推荐：来源配比、历史轮换、推荐理由生成。

选书逻辑移植自旧项目 `reading/daily.py`，但改造成可配置的服务：

- 线上书库快照（Z-Recommend / 中文热门搜索）从数据库读（`catalog.snapshot()`），
  书库与下载历史直接查 `catalog_books`，不再读文件路径；
- 本数可配（1–50），配额按偏好家族权重（书库口味占比 × 用户反馈偏置）用最大余数法分配；
- 历史轮换只降序不降质：惩罚按比例扣减，且调整后分数不低于原始分的 60%；
- 豆瓣这类无个性化来源最多占 30% 的坑，且永远不占男频网文的配额；
- 个性化供给不足时，按缺口家族做定向搜索补候选（按天缓存，失败静默跳过）；
- 用户点过「不感兴趣」的书在候选阶段就剔除，反馈还会改变家族权重；
- 豆瓣抓取失败时用本地缓存，缓存也缺时只用 Z-Library 数据，不抛异常；
- 推荐理由在启用大模型时由 `services.llm.chat()` 生成，任何失败都回退模板文案。

调用入口：`generate(count)` -> `{"day": "YYYY-MM-DD", "count": n, "books": [Book]}`，
并写入 `booklists` 表。
"""
from __future__ import annotations

import json
import logging
import math
import random
import re
import threading
import time
import urllib.parse
from collections import Counter, defaultdict
from datetime import date, datetime
from html import unescape
from typing import Callable

from .. import config
from ..db import connect, init_db
from . import catalog, feedback
from . import tags as tags_svc
from . import taste as taste_svc
from .taxonomy import (
    AUTHOR_HINTS,
    BAIT_TITLE,
    BIG_BOX,
    COLLECTION_AUTHORS,
    DOUBAN_FAMILY,
    FAMILY_TO_CATEGORY,
    HOT_ALLOWED,
    HOT_BANNED,
    HOT_QUERIES,
    HOT_RELAXED,
    INTEREST_WEIGHTS,
    category_title,
    clean_author,
    clean_text,
    core_key,
    display_title,
    family_of,
    family_weight,
    is_explicit_adult,
    primary_category,
)

log = logging.getLogger(__name__)

# ------------------------------------------------------------------ 常量

# 书单按「偏好家族」配额，不再按来源配额（来源配额会把文学堆满）。
FAMILY_ORDER: tuple[str, ...] = (
    "webnovel", "suspense", "psychology", "history",
    "literature", "learning", "business", "scifi",
)
SOURCE_LABEL = {"zhot": "Z-热门", "zrec": "Z-推荐", "zsearch": "Z-搜索",
                "douban": "豆瓣热榜"}
# 豆瓣是无个性化的大众榜单：最多占 ceil(count*0.3) 个坑，且只补个性化来源供不上的方向。
DOUBAN_SHARE = 0.3
# 轮换惩罚不得让一本书掉到原始分的 60% 以下：宁可重复好书，也不要为轮换引入不对味的书。
RECENCY_FLOOR = 0.6
# 反馈把某方向权重压到 60% 以下时，它不再参与「余数抢位」，避免小方向靠凑整挤进书单。
REMAINDER_BIAS_MIN = 0.6
COUNT_MIN, COUNT_MAX = 1, 50

# 定向搜索：关键词按偏好家族分组（书库口味 + Z-Library 搜索补候选）。
SEARCH_GENRES: dict[str, tuple[str, ...]] = {
    # 男频网文优先搜索词：把玄幻/仙侠/都市/系统流等放在前面；「无限流」在
    # Z-Library 的结果大量是耽美/女频，且用户已连续踩过 4 本，不再作为默认方向。
    "webnovel": ("玄幻", "仙侠", "修真", "修仙", "网游", "末世"),
    "suspense": ("盗墓", "悬疑", "克苏鲁"),
    "psychology": ("心理学",),
    "history": ("历史",),
    "literature": ("文学",),
    "scifi": ("科幻",),
}
# 明确是男频网文方向的搜索词：结果里书名不一定带「玄幻/仙侠」等字样（如《武动乾坤》
# 《凡人修仙传》），按书名规则会归到「其他」；这种词下的结果必须按 男频网文 信任分类，
# 否则整个男频方向永远没有候选。
# 只有这些词在 Z-Library 的搜索结果基本确定是男频小说（玄幻/仙侠），书名的
# 分类兜底可以信任；「高武/都市/系统流」等词会搜出《高宗武回忆录》《高等数学》，
# 或大量非小说/女频内容，不信任。
WEBNOVEL_QUERY_KEYWORDS = frozenset({"玄幻", "仙侠", "修真", "修仙"})
# Z-Library 搜索「仙侠」等词会混入女频言情/耽美；偏好男频时过滤这些作者与标题
FEMALE_WEBNOVEL_AUTHORS = frozenset({
    "九鹭非香", "归鸿落雪", "妾在山阳", "随宇而安", "墨书白", "白鹭成双", "十四郎",
    "匪我思存", "桐华", "辛夷坞", "顾漫", "吱吱", "关心则乱", "希行", "蒋胜男",
    "蓝色狮", "一度君华", "蜀客", "月出云", "青青谁笑", "电线", "耳雅", "颜凉雨",
    "巫哲", "木苏里", "墨香铜臭", "淮上", "水千丞", "唐七公子", "明月珰", "玖月晞",
    "丁墨", "尾鱼", "青丘千夜", "壶鱼辣椒", "桑沃", "条纹花瓶", "居一木", "骑鲸南去",
    "阿辞姑娘", "青竹叶", "千山茶客", "笑佳人",
})
FEMALE_WEBNOVEL_TITLE = re.compile(
    r"嫡女|庶女|王妃|皇后|宠妃|娘娘|贵妃|世子妃|公主|娇妻|甜宠|虐恋|先婚后爱|"
    r"豪门|千金|白月光|替身|女配|炮灰|宅斗|宫斗|穿成|穿书|快穿|嫡嫁|医女|毒妃|"
    r"表妹|小娘子|将军夫人|首辅家的|摄政王|凤归|宫墙柳|折腰|将门毒后|夫人|女将星|守寡后|重生之"
)


def _looks_female_oriented(title: str, author: str, keyword: str) -> bool:
    """男频方向搜索时，过滤明显女频/言情/耽美结果（作者名单 + 标题特征）。"""
    if keyword not in SEARCH_GENRES.get("webnovel", ()):
        return False
    if author and any(name in author for name in FEMALE_WEBNOVEL_AUTHORS):
        return True
    return bool(FEMALE_WEBNOVEL_TITLE.search(title or ""))
# 每次生成最多搜几个词：Z-Library 搜索要起浏览器，一次约 5 秒，必须限量。
SEARCH_MAX_QUERIES = 6
# 搜索结果缓存可跨天复用（不要求同一天）：书架变化很慢，7 天内都算有效。
SEARCH_CACHE_DAYS = 7
# 搜索结果的评分门槛（与中文热门搜索一致）。
SEARCH_MIN_RATING = 4.5
# 语言：搜索结果里空语言视为未知，仍可用。
SEARCH_LANG_OK = ("chinese", "zh", "中文", "")

UA = (
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) "
    "AppleWebKit/537.36 (KHTML, like Gecko) Chrome/142.0.0.0 Safari/537.36"
)
HTTP_TIMEOUT = 10.0  # 单次抓取超时（秒）
DOUBAN_SECTIONS = [
    ("全部", "https://book.douban.com/chart"),
    ("历史文化", "https://book.douban.com/chart?subcat=history"),
    ("社会纪实", "https://book.douban.com/chart?subcat=social"),
    ("小说", "https://book.douban.com/chart?subcat=novel"),
    ("文学", "https://book.douban.com/chart?subcat=literary"),
]
DOUBAN_TAGS = ["心理学", "历史", "中国史", "小说", "推理", "文学"]
DOUBAN_MIN_RATING, DOUBAN_MIN_VOTES = 8.0, 200
DOUBAN_CACHE_TTL = 6 * 3600  # 缓存 6 小时内直接用，避免每次刷新都去抓豆瓣
HISTORY_KEEP_DAYS = 45

# 豆瓣缓存：仓库里只放结构样例；运行时抓到的池子落在数据目录。
DOUBAN_CACHE_REPO = config.static_dir().parent.parent / "data" / "douban_pool.json"


def douban_cache_path():
    """豆瓣候选缓存文件（数据目录优先，其次仓库 data/ 下的样例）。"""
    home = config.data_home() / "douban_pool.json"
    if home.exists():
        return home
    return DOUBAN_CACHE_REPO


# 可在测试里替换成假抓取函数。
fetcher: Callable[[str], str] = lambda url: _http_get(url)  # noqa: E731


# ------------------------------------------------------------------ 基础工具


def _today() -> str:
    return datetime.now().strftime("%Y-%m-%d")


def _clamp(value: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return max(lo, min(hi, value))


def _http_get(url: str, timeout: float = HTTP_TIMEOUT) -> str:
    """抓一个网页（10 秒超时，失败抛异常由上层兜底）。"""
    headers = {
        "User-Agent": UA,
        "Accept-Language": "zh-CN,zh;q=0.9",
        "Accept": "text/html,application/xhtml+xml,application/json;q=0.9,*/*;q=0.8",
    }
    import httpx  # 延迟导入：书单热路径不发网络，就不必付 httpx 的导入成本

    with httpx.Client(timeout=timeout, follow_redirects=True) as client:
        resp = client.get(url, headers=headers)
        resp.raise_for_status()
        return resp.text


# ------------------------------------------------------------------ 已拥有判定


def owned_keys(library: list[dict], downloads: list[dict]) -> set[str]:
    """书库 + 下载历史里已有的书（core_key 归一化）。"""
    keys: set[str] = set()
    for item in [*library, *downloads]:
        title = str(item.get("title", ""))
        key = core_key(title)
        if key:
            keys.add(key)
        # 套装/合集实际书名（如「三津田信三经典推理小说集（套装共四册）…包括如首无作祟之物…」）
        # 的 core_key 会截掉括号内容；把原始书名也放进 owned，is_owned 的子串匹配
        # 才能识别「用户下载的套装里包含推荐的单本《如首无作祟之物》」。
        raw = clean_text(title)
        if raw and raw != key:
            keys.add(raw)
        # 「毛泽东选集（1-7卷…）」这类套装的不同写法：再按冒号前的主名收一次
        root_key = core_key(re.split(r"[:：]", clean_text(title))[0])
        if len(root_key) >= 3:
            keys.add(root_key)
    return keys


def is_owned(title: str, owned: set[str]) -> bool:
    """判断一本书是否已在书库里（含子串包含的近似写法）。"""
    key = core_key(title)
    if not key:
        return True
    if key in owned:
        return True
    for other in owned:
        if len(other) >= 3 and (other in key or key in other):
            return True
    return False


def _rejected(item: dict, excluded: set[str]) -> bool:
    """用户点过「不感兴趣」的书：任何来源都要剔除。"""
    return bool(excluded) and str(item.get("key") or "") in excluded


# ------------------------------------------------------------------ 候选池：Z-Library


def build_online_candidates(library: list[dict],
                            zrecommend: list[dict],
                            hot_queries: dict[str, list[dict]],
                            downloads: list[dict] | None = None,
                            owned: set[str] | None = None,
                            excluded: set[str] | None = None) -> tuple[list[dict], list[dict]]:
    """从快照里构造 (Z-推荐, Z-热门) 两池候选。

    纯函数，不读写数据库；`library` / `downloads` 用于排除已拥有的书，
    `excluded` 是用户点过「不感兴趣」的 core_key 集合。
    """
    if owned is None:
        owned = owned_keys(library, downloads or [])
    excluded = excluded or set()

    zrec: list[dict] = []
    seen_rec: set[str] = set()
    for rank, item in enumerate(zrecommend or []):
        raw_title = clean_text(item.get("title", ""))
        if not raw_title or is_explicit_adult(raw_title):
            continue
        if is_owned(raw_title, owned) or BIG_BOX.search(raw_title):
            continue
        key = core_key(raw_title)
        if not key or key in seen_rec:
            continue
        if key in excluded:
            continue
        cat = primary_category(category_title(raw_title))
        if cat == "其他":
            continue
        seen_rec.add(key)
        author = clean_author(item.get("author", ""))
        if not author or author in ("某作者", "佚名", "未知作者"):
            author = AUTHOR_HINTS.get(display_title(raw_title), "")
        score = 3.0 + 2.1 * family_weight(cat)
        zrec.append({
            "title": display_title(raw_title), "raw_title": raw_title, "author": author,
            "source": "zrec", "source_label": SOURCE_LABEL["zrec"], "category": cat,
            "family": family_of(cat), "score": round(score, 3), "key": key,
            "rec_rank": rank, "rating": 0.0, "votes": 0, "url": "",
            "note": f"Z-Recommend 按账号口味算出的新书；对口方向：{cat}",
        })

    known_authors = {
        clean_author(item.get("author", ""))
        for item in (zrecommend or [])
        if clean_author(item.get("author", ""))
    }
    zhot: list[dict] = []
    seen_hot: set[str] = set()
    queries = hot_queries if isinstance(hot_queries, dict) else {}
    for query, allowed, label in _iter_queries(queries):
        for raw_rank, item in enumerate(queries.get(query) or [], 1):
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
            if is_owned(raw_title, owned) or (HOT_BANNED.search(title) or BAIT_TITLE.search(title)) or len(title) > 38:
                continue
            author = clean_author(item.get("author", ""))
            if author and any(name in author for name in COLLECTION_AUTHORS):
                continue
            cat = primary_category(category_title(raw_title))
            if cat == "其他" and query in WEBNOVEL_QUERY_KEYWORDS:
                cat = "男频网文"
            if cat not in allowed:
                continue
            key = core_key(raw_title)
            if not key or key in seen_hot or key in seen_rec:
                continue
            if key in excluded:
                continue
            seen_hot.add(key)
            if not author or author in ("某作者", "佚名", "未知作者"):
                author = AUTHOR_HINTS.get(title, "")
            rank_bonus = max(0.0, 0.45 - 0.025 * (raw_rank - 1))
            author_bonus = 0.08 if author and author in known_authors else 0.0
            score = (3.3 + 2.1 * family_weight(cat) + rank_bonus
                     + (0.15 if rating >= 4.9 else 0.0) + author_bonus)
            zhot.append({
                "title": title, "raw_title": raw_title, "author": author,
                "source": "zhot", "source_label": f"{SOURCE_LABEL['zhot']}·{label}", "category": cat,
                "family": family_of(cat), "score": round(score, 3), "key": key,
                "rec_rank": raw_rank, "rating": rating, "votes": 0, "url": "",
                "note": f"Z-Library 搜索「{query}」按热度排第 {raw_rank}；对口方向：{cat}",
            })

    # 同一本书可能在多个搜索词下出现，保留更高分的版本
    hot_by_key: dict[str, dict] = {}
    for item in zhot:
        current = hot_by_key.get(item["key"])
        if current is None or item["score"] > current["score"]:
            hot_by_key[item["key"]] = item
    zhot = sorted(hot_by_key.values(), key=lambda x: (-x["score"], x["rec_rank"], x["title"]))
    return zrec, zhot


def _iter_queries(queries: dict) -> list[tuple[str, set[str], str]]:
    """搜索词 -> (词, 允许分类, 显示用的词)。先跑固定白名单，再补快照里其余的中文词。"""
    plan: list[tuple[str, set[str], str]] = []
    used: set[str] = set()
    for query in HOT_QUERIES:
        if query in queries:
            plan.append((query, HOT_ALLOWED.get(query, set()), query))
            used.add(query)
    for query in queries:
        if query in used or not isinstance(queries.get(query), list):
            continue
        if query in HOT_RELAXED:
            plan.append((query, HOT_RELAXED[query], query))
        elif query in HOT_ALLOWED:
            plan.append((query, HOT_ALLOWED[query], query))
    return plan


# ------------------------------------------------------------------ 定向搜索（补充供给）

_SEARCH_TABLE = """
CREATE TABLE IF NOT EXISTS search_cache (
    keyword    TEXT NOT NULL,
    day        TEXT NOT NULL,
    payload    TEXT NOT NULL,
    created_at REAL NOT NULL,
    PRIMARY KEY (keyword, day)
);
"""


def _ensure_search_cache(conn) -> None:
    """搜索词缓存表：同一天同一个词只搜一次。"""
    conn.executescript(_SEARCH_TABLE)


def _search_cache_get(keyword: str, day: str | None = None) -> list[dict] | None:
    """读最近的搜索结果；没搜过或缓存过期返回 None（与「搜过但没结果」区分开）。

    `day` 参数保留兼容旧调用方，但缓存不再绑定单日：同一关键词 `SEARCH_CACHE_DAYS`
    天内的结果都直接复用，**不会在这里触发任何网络请求**。
    """
    init_db()
    try:
        with connect() as conn:
            _ensure_search_cache(conn)
            row = conn.execute(
                "SELECT payload, created_at FROM search_cache WHERE keyword = ? "
                "ORDER BY created_at DESC LIMIT 1",
                (keyword,),
            ).fetchone()
    except Exception as exc:  # noqa: BLE001 - 缓存不可用就当没搜过
        log.warning("搜索缓存读取失败：%s", exc)
        return None
    if row is None:
        return None
    try:
        if time.time() - float(row["created_at"] or 0) > SEARCH_CACHE_DAYS * 86400:
            return None
    except (TypeError, ValueError):
        return None
    try:
        cards = json.loads(row["payload"])
    except (TypeError, json.JSONDecodeError):
        return []
    return cards if isinstance(cards, list) else []


def _search_cache_put(keyword: str, day: str, cards: list[dict]) -> None:
    """写搜索结果缓存（失败不影响书单）。"""
    try:
        with connect() as conn:
            _ensure_search_cache(conn)
            conn.execute(
                "INSERT INTO search_cache(keyword, day, payload, created_at) "
                "VALUES(?,?,?,?) ON CONFLICT(keyword, day) DO UPDATE SET "
                "payload = excluded.payload, created_at = excluded.created_at",
                (keyword, day, json.dumps(cards, ensure_ascii=False), time.time()),
            )
    except Exception as exc:  # noqa: BLE001
        log.warning("搜索缓存写入失败：%s", exc)


def _default_searcher(keyword: str) -> list[dict]:
    """真搜索：起 Playwright 打开 Z-Library 搜索页。慢（约 5 秒/次），所以必须缓存。"""
    from .zlib_client import ZlibClient

    return ZlibClient().search(keyword)


# 测试里替换成假搜索，避免起浏览器。
searcher: Callable[[str], list[dict]] = _default_searcher


def search_keywords(library_titles: list[str],
                    liked_authors: set[str] | None = None,
                    wanted_families: list[str] | None = None,
                    limit: int = SEARCH_MAX_QUERIES) -> list[str]:
    """按书库口味派生搜索词：先补缺口最大的方向，再补书库高频作者。

    `wanted_families` 是「个性化来源供不上」的家族（按缺口降序）；为空时按书库占比。
    """
    counts = Counter(family_of(primary_category(category_title(title))) for title in library_titles or [])
    families = list(wanted_families or [])
    for family, _ in sorted(counts.items(), key=lambda kv: -kv[1]):
        if family in FAMILY_ORDER and family not in families:
            families.append(family)

    words: list[str] = []
    pools = [SEARCH_GENRES.get(family, ()) for family in families]
    # 轮询各家族，保证覆盖广度：每个方向先出一个词，再出第二个
    depth = max((len(pool) for pool in pools), default=0)
    for index in range(depth):
        for pool in pools:
            if index < len(pool):
                words.append(pool[index])
    if liked_authors:
        words.extend(sorted(liked_authors))
    # 去重保序
    seen: set[str] = set()
    out: list[str] = []
    for word in words:
        if word and word not in seen:
            seen.add(word)
            out.append(word)
    return out[:max(1, limit)]


def build_search_candidates(keywords: list[str],
                            owned: set[str],
                            excluded: set[str] | None = None,
                            known_keys: set[str] | None = None,
                            day: str | None = None,
                            allow_network: bool = False) -> list[dict]:
    """定向搜索结果 -> 候选（来源 zsearch）。

    默认 **只读缓存**（`allow_network=False`）：书单生成热路径里绝不发网络请求。
    需要补充供给时由 `warm_search_cache()` 在后台/CLI 里显式预热缓存。
    走与中文热门搜索同一套过滤（已拥有 / 敏感词 / 杂志教材 / 评分 / 超大套装）；
    单个词失败只跳过该词，绝不影响书单生成。
    """
    excluded = excluded or set()
    known_keys = known_keys if known_keys is not None else set()
    day = day or _today()
    out: list[dict] = []

    for keyword in keywords:
        cards = _search_cache_get(keyword, day)
        if cards is None:
            if not allow_network:
                continue          # 缓存里没有就跳过，不在这里起浏览器搜
            try:
                cards = searcher(keyword) or []
            except Exception as exc:  # noqa: BLE001 - 搜索失败静默降级
                log.info("定向搜索「%s」失败，已跳过：%s", keyword, exc)
                cards = []
            _search_cache_put(keyword, day, cards)
        for rank, card in enumerate(cards, 1):
            item = _card_to_candidate(card, keyword, rank, owned, excluded, known_keys)
            if item is None:
                continue
            known_keys.add(item["key"])
            out.append(item)
    return out


def warm_search_cache(keywords: list[str], day: str | None = None,
                      limit: int = SEARCH_MAX_QUERIES) -> dict:
    """**显式**预热定向搜索缓存（会起 Playwright，慢，每词约 5~40 秒）。

    只应该由后台任务/CLI 调用，不在书单生成热路径里。
    返回 `{"searched": n, "cached": n}`。
    """
    day = day or _today()
    searched = 0
    cached = 0
    for keyword in [k for k in keywords if k][:max(1, int(limit))]:
        if _search_cache_get(keyword, day) is not None:
            cached += 1
            continue
        try:
            cards = searcher(keyword) or []
        except Exception as exc:  # noqa: BLE001
            # 失败（反爬跳转/超时）不能写空缓存：否则 7 天内都会误以为该词没结果
            log.info("预热搜索「%s」失败，不写缓存：%s", keyword, exc)
            continue
        _search_cache_put(keyword, day, cards)
        searched += 1
    return {"searched": searched, "cached": cached}


def _card_to_candidate(card: dict, keyword: str, rank: int,
                       owned: set[str], excluded: set[str],
                       known_keys: set[str]) -> dict | None:
    """把 Z-Library 搜索结果卡转成候选；不合格返回 None。"""
    if not isinstance(card, dict):
        return None
    raw_title = clean_text(card.get("title") or "")
    title = display_title(raw_title)
    if not title or is_explicit_adult(raw_title):
        return None
    if str(card.get("language") or "").lower() not in SEARCH_LANG_OK:
        return None
    rating = float(card.get("rating") or 0)
    if rating < SEARCH_MIN_RATING:
        return None
    if is_owned(raw_title, owned) or (HOT_BANNED.search(title) or BAIT_TITLE.search(title)) or BIG_BOX.search(title):
        return None
    if len(title) > 38:
        return None
    author = clean_author(card.get("author") or "")
    if author and any(name in author for name in COLLECTION_AUTHORS):
        return None
    key = core_key(raw_title)
    if not key or key in excluded or key in known_keys:
        return None
    cat = primary_category(category_title(raw_title))
    if cat == "其他" and keyword in WEBNOVEL_QUERY_KEYWORDS:
        cat = "男频网文"
    if cat == "其他" or family_of(cat) == "other":
        return None
    if _looks_female_oriented(title, author, keyword):
        return None
    score = (3.2 + 2.1 * family_weight(cat)
             + max(0.0, 0.3 - 0.02 * (rank - 1))
             + (0.15 if rating >= 4.9 else 0.0))
    return {
        "title": title, "raw_title": raw_title, "author": author,
        "source": "zsearch", "source_label": f"{SOURCE_LABEL['zsearch']}·{keyword}",
        "category": cat, "family": family_of(cat), "score": round(score, 3),
        "key": key, "rec_rank": rank, "rating": rating, "votes": 0, "url": "",
        "note": f"Z-Library 搜索「{keyword}」第 {rank} 条；对口方向：{cat}",
    }


# ------------------------------------------------------------------ 候选池：豆瓣


def parse_douban_chart(html: str, section: str) -> list[dict]:
    """解析豆瓣「最受关注图书」榜单页。"""
    items = []
    for block in re.split(r'<li class="media clearfix">', html)[1:]:
        match = re.search(r'<h2 class="clearfix">\s*<a[^>]*href="([^"]+)"[^>]*>(.*?)</a>', block, re.S)
        if not match:
            continue
        url, title = match.group(1), clean_text(re.sub(r"<[^>]+>", "", match.group(2)))
        m_abs = re.search(r'<p class="subject-abstract color-gray">(.*?)</p>', block, re.S)
        abstract = clean_text(re.sub(r"<[^>]+>", "", m_abs.group(1))) if m_abs else ""
        m_rating = re.search(r'<span class="font-small fleft">\s*([\d.]+)\s*</span>', block)
        rating = float(m_rating.group(1)) if m_rating else 0.0
        m_votes = re.search(r'\((\d+)人评价\)', block)
        votes = int(m_votes.group(1)) if m_votes else 0
        tags: list[str] = []
        streak = 0
        for raw_tag in re.findall(r'<span class="tag">(.*?)</span>', block, re.S):
            tag = clean_text(re.sub(r"<[^>]+>", "", raw_tag))
            streak_match = re.match(r"连续上榜(\d+)个月", tag)
            if streak_match:
                streak = max(streak, int(streak_match.group(1)))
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
    """解析豆瓣标签页。"""
    items = []
    for block in re.split(r'<li class="subject-item">', html)[1:]:
        match = re.search(r'<h2>\s*<a href="([^"]+)"[^>]*>(.*?)</a>', block, re.S)
        if not match:
            continue
        title = clean_text(re.sub(r"<[^>]+>", " ", match.group(2)))
        title = re.split(r"\s:\s", title)[0].strip()
        m_pub = re.search(r'<div class="pub">(.*?)</div>', block, re.S)
        abstract = clean_text(re.sub(r"<[^>]+>", "", m_pub.group(1))) if m_pub else ""
        m_rating = re.search(r'<span class="rating_nums">\s*([\d.]+)\s*</span>', block)
        rating = float(m_rating.group(1)) if m_rating else 0.0
        m_votes = re.search(r'\((\d+)人评价\)', block)
        votes = int(m_votes.group(1)) if m_votes else 0
        if title:
            items.append({
                "title": title, "url": match.group(1), "abstract": abstract, "rating": rating,
                "votes": votes, "tags": [tag], "streak": 0,
                "sections": [f"标签·{tag}"], "source": "douban",
            })
    return items


def merge_douban_pool(pool: list[dict]) -> list[dict]:
    """同一本书在多个栏目出现时合并成一条。"""
    merged: dict[str, dict] = {}
    for item in pool or []:
        key = core_key(item.get("title", ""))
        if not key:
            continue
        current = merged.get(key)
        if current is None:
            merged[key] = dict(item)
            continue
        current["tags"] = list(dict.fromkeys([*current.get("tags", []), *item.get("tags", [])]))
        current["sections"] = list(dict.fromkeys([*current.get("sections", []), *item.get("sections", [])]))
        current["streak"] = max(int(current.get("streak", 0)), int(item.get("streak", 0)))
        current["votes"] = max(int(current.get("votes", 0)), int(item.get("votes", 0)))
        current["rating"] = max(float(current.get("rating", 0)), float(item.get("rating", 0)))
        if len(str(item.get("abstract") or "")) > len(str(current.get("abstract") or "")):
            current["abstract"] = item.get("abstract", "")
    return list(merged.values())


def fetch_douban_pool() -> list[dict]:
    """抓豆瓣榜单与标签页；单页失败只跳过该页，全部失败返回空列表。"""
    pool: list[dict] = []
    for section, url in DOUBAN_SECTIONS:
        try:
            pool.extend(parse_douban_chart(fetcher(url), section))
        except Exception as exc:  # noqa: BLE001 - 抓取失败不影响书单
            log.warning("豆瓣榜单 %s 抓取失败：%s", section, exc)
        time.sleep(0.4)
    for tag in DOUBAN_TAGS:
        try:
            page = fetcher("https://book.douban.com/tag/" + urllib.parse.quote(tag))
            pool.extend(parse_douban_tag(page, tag))
        except Exception as exc:  # noqa: BLE001
            log.warning("豆瓣标签 %s 抓取失败：%s", tag, exc)
        time.sleep(0.5)
    return merge_douban_pool(pool)


# 进程内缓存：key 是 (路径, mtime_ns, size)，文件没变就不重复解析 JSON。
# 之前每次 `_read_douban_cache` 都读盘 44KB；attach_many 每本书都读一次，20 本多花 1 秒多。
_DOUBAN_POOL_MEMO: dict[str, tuple[tuple[int, int], list[dict]]] = {}


def load_douban_pool(allow_fetch: bool = False) -> list[dict]:
    """取豆瓣候选（**默认完全离线**，只读本地缓存）。

    书单生成热路径用默认参数：读数据目录缓存（进程内 memo，文件没变就零解析成本），
    没有缓存就退回仓库样例；都不可用返回空列表，绝不发网络请求。
    需要刷新豆瓣池时显式调用 `refresh_douban_pool()`（抓取 + 写缓存）。
    """
    cached = _read_douban_cache()
    if cached:
        return cached
    if not allow_fetch:
        return []
    return refresh_douban_pool()


def refresh_douban_pool() -> list[dict]:
    """**显式**抓豆瓣榜单/标签并写入缓存（慢，有 10 秒级网络等待，不在热路径里）。"""
    cached = _read_douban_cache()
    pool = fetch_douban_pool()
    if pool:
        _write_douban_cache(pool)
        return pool
    if cached:
        log.info("豆瓣本次未抓到，使用缓存")
        return cached
    log.warning("豆瓣候选不可用（无缓存），仅使用 Z-Library 数据")
    return []


def _read_douban_cache() -> list[dict]:
    """读豆瓣缓存（数据目录优先，其次仓库 data/ 下的样例）；带进程内 mtime 缓存。"""
    try:
        path = douban_cache_path()
        st = path.stat()
        sig = (st.st_mtime_ns, st.st_size)
        key = str(path)
        hit = _DOUBAN_POOL_MEMO.get(key)
        if hit and hit[0] == sig:
            return hit[1]
        data = json.loads(path.read_text("utf-8"))
        if isinstance(data, list) and data:
            _DOUBAN_POOL_MEMO[key] = (sig, data)
            return data
    except Exception:
        pass
    return []


def _write_douban_cache(pool: list[dict]) -> None:
    """把抓到的豆瓣池写进数据目录（失败不影响书单）。"""
    try:
        path = config.data_home() / "douban_pool.json"
        path.write_text(json.dumps(pool, ensure_ascii=False, indent=1), "utf-8")
    except Exception as exc:  # noqa: BLE001 - 写缓存失败无所谓
        log.warning("豆瓣缓存写入失败：%s", exc)


def _cache_fresh() -> bool:
    """数据目录里的豆瓣缓存是否还在有效期内。"""
    try:
        path = config.data_home() / "douban_pool.json"
        return path.exists() and time.time() - path.stat().st_mtime <= DOUBAN_CACHE_TTL
    except OSError:
        return False


def published_year(item: dict) -> int:
    """从豆瓣出版信息里取最晚的年份。"""
    years = [int(y) for y in re.findall(r"(19[5-9]\d|20[0-4]\d)", item.get("abstract") or "")]
    return max(years) if years else 0


def douban_author(item: dict) -> str:
    """豆瓣条目没有单独作者字段，出版信息第一段就是作者。"""
    abstract = str(item.get("abstract") or "")
    first = abstract.split("/")[0].strip()
    if first and not re.search(r"(出版社|出版|ISBN|\d{4}|元|平装|精装)", first) and len(first) <= 40:
        return clean_author(first)
    return ""


def build_douban_candidates(pool: list[dict], owned: set[str], current_year: int,
                            excluded: set[str] | None = None) -> list[dict]:
    """豆瓣池 -> 候选（评分/热度/新鲜度/上榜时长加权）。

    `excluded` 是用户点过「不感兴趣」的 core_key，豆瓣侧也要剔除。
    """
    excluded = excluded or set()
    out: list[dict] = []
    for item in pool or []:
        title = clean_text(item.get("title", ""))
        key = core_key(title)
        if not key or key in excluded or is_owned(title, owned):
            continue
        rating = float(item.get("rating") or 0)
        votes = int(item.get("votes") or 0)
        if rating < DOUBAN_MIN_RATING or votes < DOUBAN_MIN_VOTES:
            continue
        cat = primary_category(" ".join([category_title(title), item.get("abstract", "")]))
        if cat == "其他":
            cat = _douban_category(item)
        family = family_of(cat)
        if family == "other":
            continue
        quality = _clamp((rating - 7.0) / 2.0)
        heat = _clamp(math.log10(max(votes, 1)) / 4.5)
        year = published_year(item)
        recency = _clamp((year - 2012) / max(1, current_year - 2012)) if year else 0.0
        steady = _clamp(int(item.get("streak", 0)) / 4.0) * 0.15
        score = 2.0 + 1.6 * family_weight(cat) + 1.2 * quality + 0.8 * heat + 0.6 * recency + steady
        note_bits: list[str] = []
        sections = [s for s in item.get("sections", []) if s != "全部"]
        if sections:
            note_bits.append("豆瓣" + "、".join(sections[:2]))
        if rating:
            note_bits.append(f"★{rating:.1f}（{votes}人评价）")
        if int(item.get("streak", 0)) >= 2:
            note_bits.append(f"连续上榜 {int(item['streak'])} 个月")
        out.append({
            "title": title, "raw_title": title, "author": douban_author(item),
            "url": item.get("url", ""), "abstract": item.get("abstract", ""),
            "source": "douban", "source_label": SOURCE_LABEL["douban"],
            "category": cat, "family": family, "score": round(score, 3), "key": key,
            "rating": rating, "votes": votes, "tags": item.get("tags", []),
            "rec_rank": 999,
            "note": "；".join(note_bits) or f"豆瓣热榜；对口方向：{cat}",
        })
    return out


def _douban_category(item: dict) -> str:
    """豆瓣条目按标签/栏目归类（未命中返回「其他」）。"""
    for raw in [*item.get("sections", []), *item.get("tags", [])]:
        key = str(raw or "").removeprefix("标签·")
        if key in DOUBAN_FAMILY:
            return FAMILY_TO_CATEGORY.get(DOUBAN_FAMILY[key], "其他")
    return "其他"


# ------------------------------------------------------------------ 历史与打分


def load_history(day: str, days: int = HISTORY_KEEP_DAYS) -> dict[str, list[str]]:
    """从 booklists 表读近 N 天的已选书目：core_key -> [日期...]。"""
    init_db()
    try:
        today = date.fromisoformat(day)
        start = today.toordinal() - days
        with connect() as conn:
            rows = conn.execute(
                "SELECT day, payload FROM booklists WHERE day <= ? ORDER BY day DESC LIMIT ?",
                (day, days * 2),
            ).fetchall()
    except Exception as exc:  # noqa: BLE001 - 历史不可用不影响选书
        log.warning("读取书单历史失败：%s", exc)
        return {}

    history: dict[str, list[str]] = {}
    for row in rows:
        try:
            if date.fromisoformat(str(row["day"])).toordinal() < start:
                continue
            payload = json.loads(row["payload"])
        except Exception:
            continue
        for book in payload.get("books", []) if isinstance(payload, dict) else []:
            key = core_key(str(book.get("title", "")))
            if key:
                history.setdefault(key, []).append(str(row["day"]))
    return history


def recency_penalty(key: str, history: dict[str, list[str]], day: str) -> float:
    """近 3 天重罚、14 天内轻罚，返回「相对原始分的扣减比例」（0~0.45）。

    与旧版的区别：不再返回绝对分值。绝对扣减会把小池子里的书打到负分，
    导致轮换被迫引入不对味的书；改成比例后由 `adjusted_score` 统一兜底。
    """
    today = date.fromisoformat(day)
    recent: list[int] = []
    for raw in history.get(key, []):
        try:
            delta = (today - date.fromisoformat(str(raw))).days
        except Exception:
            continue
        if 0 < delta <= 21:
            recent.append(delta)
    if not recent:
        return 0.0
    delta = min(recent)
    if delta <= 1:
        return 0.45
    if delta <= 3:
        return 0.40
    if delta <= 7:
        return 0.25
    if delta <= 14:
        return 0.12
    return 0.05


def adjusted_score(item: dict, day: str, history: dict[str, list[str]]) -> float:
    """基础分 + 每日微抖动 - 历史惩罚，但**不低于原始分的 60%**。

    轮换只能把一本书往后排，不能把它变得比不对味的书更差：
    宁可重复一本好书，也不要为了「不重复」把书单填成杂牌。
    """
    base = float(item.get("score") or 0)
    if item.get("source") == "zhot":
        jitter = 0.0
    else:
        rng = random.Random(f"{day}|{item.get('source')}|{item.get('key')}")
        jitter = rng.uniform(-0.05, 0.05)
    penalty = recency_penalty(item.get("key", ""), history, day) * base
    return max(base + jitter - penalty, base * RECENCY_FLOOR)


# ------------------------------------------------------------------ 配额（按偏好家族）


PREFERRED_FAMILY_BOOST = 2.2


def preferred_families() -> list[str]:
    """读取用户明确偏好的家族（设置 `preferred_families`，如 ["webnovel"]）。"""
    try:
        raw = config.load_settings().get("preferred_families") or []
    except Exception:
        raw = []
    if not isinstance(raw, (list, tuple)):
        raw = [raw]
    out: list[str] = []
    for item in raw:
        fam = str(item or "").strip()
        if fam in FAMILY_ORDER and fam not in out:
            out.append(fam)
    return out


def family_weights(bias: dict[str, float] | None = None,
                   preferred: list[str] | set[str] | None = None) -> dict[str, float]:
    """每个偏好家族的有效权重 = 书库口味占比 × 用户反馈偏置 × 明确偏好加成。

    `bias` 来自 `feedback.family_bias()`（范围 0.5–1.8，默认 1.0）。
    明确偏好（`preferred_families`，如男频网文）至少按 1.0 计，再乘 2.2，
    不会因为用户之前随手点过几本同类「不感兴趣」就被压回去。
    """
    bias = bias or {}
    preferred_set = set(preferred) if preferred is not None else set(preferred_families())
    weights = {}
    for family in FAMILY_ORDER:
        base = float(INTEREST_WEIGHTS.get(family, 0.0))
        if base <= 0:
            continue
        b = float(bias.get(family, 1.0) or 1.0)
        if family in preferred_set:
            b = max(b, 1.0) * PREFERRED_FAMILY_BOOST
        weights[family] = base * b
    return weights


def _allocate_by_weights(want: int,
                         weights: dict[str, float],
                         bias: dict[str, float]) -> dict[str, int]:
    """按权重用最大余数法把 want 个坑分给各偏好家族（主分配）。"""
    if want <= 0:
        return {}
    total = sum(weights.values()) or 1.0
    raw = {family: want * weight / total for family, weight in weights.items()}

    quota = {family: int(value) for family, value in raw.items()}
    remainder = want - sum(quota.values())

    def eligible(family: str) -> bool:
        return float(bias.get(family, 1.0) or 1.0) >= REMAINDER_BIAS_MIN

    order = sorted(
        raw,
        key=lambda family: (raw[family] - int(raw[family]), weights[family]),
        reverse=True,
    )
    pool = [family for family in order if eligible(family)] or order
    for family in pool:
        if remainder <= 0:
            break
        quota[family] += 1
        remainder -= 1
    # 余数还没分完（家族数少于 want 的极端情况）：按权重从高到低继续补
    while remainder > 0:
        family = max(weights, key=lambda name: weights[name])
        quota[family] += 1
        remainder -= 1
    return {family: count for family, count in quota.items() if count > 0}


def _family_feedback_counts() -> dict[str, int]:
    """每个 family 的用户反馈条数（like + dislike）。

    用于探索位优先给「用户反馈少」的方向：反馈越少，越该被探索到。
    读不到反馈表时返回空字典，探索位退回纯权重排序。
    """
    try:
        init_db()
        with connect() as conn:
            rows = conn.execute(
                "SELECT family, COUNT(*) AS n FROM feedback "
                "WHERE family != '' GROUP BY family"
            ).fetchall()
        return {str(row["family"]): int(row["n"]) for row in rows}
    except Exception as exc:  # noqa: BLE001 - 反馈不可用不影响配额
        log.warning("读取家族反馈计数失败：%s", exc)
        return {}


def allocate_family_quota(want: int,
                          weights: dict[str, float] | None = None,
                          bias: dict[str, float] | None = None,
                          explore: float = 0.0) -> dict[str, int]:
    """按权重用最大余数法把 want 个坑分给各偏好家族，并预留探索位。

    - 主分配：`want * (1 - explore)` 个坑按权重分配（整数部分先落地，
      余数按小数部分从大到小补；被反馈压到 `REMAINDER_BIAS_MIN` 以下的
      家族不参与「余数抢位」）；
    - 探索位：`want * explore` 个坑从「权重最低的几个 family」里轮转分配，
      每个 family 至多拿一个探索位，优先给用户反馈少的方向；
    - `explore=0` 时与旧行为完全一致（不破坏现有测试）。
    """
    weights = weights or family_weights(bias)
    bias = bias or {}
    want = max(COUNT_MIN, int(want))
    if not weights:
        return {}
    explore = max(0.0, min(0.5, float(explore)))
    explore_slots = int(round(want * explore))
    main_want = max(0, want - explore_slots)

    quota = _allocate_by_weights(main_want, weights, bias)
    if explore_slots > 0:
        # 探索位：权重最低的 family 优先；权重相同时优先给用户反馈少的。
        counts = _family_feedback_counts()
        order = sorted(
            weights,
            key=lambda family: (counts.get(family, 0), weights[family], family),
        )
        for family in order[:explore_slots]:
            quota[family] = quota.get(family, 0) + 1
    return {family: count for family, count in quota.items() if count > 0}


def douban_quota(want: int) -> int:
    """豆瓣这类无个性化的大众榜单最多占 ceil(count*0.3) 个坑。"""
    return max(1, math.ceil(max(1, int(want)) * DOUBAN_SHARE))


def _rank_key(history: dict[str, list[str]], day: str):
    """统一排序键：调整后分数降序 -> 排名 -> 标题。"""
    return lambda item: (
        -adjusted_score(item, day, history),
        item.get("rec_rank", 999),
        item.get("title", ""),
    )


def choose_books(personalized: list[dict],
                 douban: list[dict],
                 history: dict[str, list[str]],
                 day: str,
                 want: int,
                 weights: dict[str, float] | None = None,
                 bias: dict[str, float] | None = None) -> list[dict]:
    """按偏好家族配额选书：个性化来源优先，豆瓣只补缺口。

    规则：
    1. 每个家族先按配额从个性化来源（Z-推荐 / 中文热门 / 定向搜索）里取；
    2. 个性化供不上的家族，才用豆瓣补，且豆瓣总量不超过 `douban_quota(want)`；
    3. 豆瓣永远不补 webnovel（用户的口味主场不该被大众榜单占坑）；
    4. 仍有缺口时，从个性化来源里跨家族补满，最后才动用豆瓣余量。
    """
    want = max(COUNT_MIN, int(want))
    quota = allocate_family_quota(want, weights, bias)
    key = _rank_key(history, day)

    by_family: dict[str, list[dict]] = defaultdict(list)
    for item in sorted(personalized, key=key):
        by_family[item.get("family") or "other"].append(item)
    douban_by_family: dict[str, list[dict]] = defaultdict(list)
    for item in sorted(douban, key=key):
        douban_by_family[item.get("family") or "other"].append(item)

    chosen: list[dict] = []
    chosen_keys: set[str] = set()
    used_families: Counter = Counter()
    douban_left = douban_quota(want)

    def take(item: dict) -> None:
        chosen.append(item)
        chosen_keys.add(item["key"])
        used_families[item.get("family") or "other"] += 1

    def take_douban(item: dict) -> bool:
        nonlocal douban_left
        if douban_left <= 0 or item["key"] in chosen_keys:
            return False
        if (item.get("family") or "other") == "webnovel":
            return False
        take(item)
        douban_left -= 1
        return True

    # 家族顺序：配额大的先选（保证强项先拿满）
    order = sorted(quota, key=lambda family: (-quota[family], -weights.get(family, 0.0)
                                              if weights else 0.0))
    for family in order:
        need = quota[family]
        for item in by_family.get(family, []):
            if used_families[family] >= need:
                break
            if item["key"] not in chosen_keys:
                take(item)
        # 个性化供不上这个家族 -> 用豆瓣补（webnovel 除外）
        if used_families[family] < need and family != "webnovel":
            for item in douban_by_family.get(family, []):
                if used_families[family] >= need or douban_left <= 0:
                    break
                take_douban(item)

    # 仍有缺口：个性化来源跨家族补满
    if len(chosen) < want:
        for item in sorted(personalized, key=key):
            if len(chosen) >= want:
                break
            if item["key"] not in chosen_keys:
                take(item)

    # 最后才动用豆瓣余量（仍受总量上限约束，且不碰 webnovel）
    if len(chosen) < want:
        for item in sorted(douban, key=key):
            if len(chosen) >= want or douban_left <= 0:
                break
            take_douban(item)

    return chosen[:want]


# ------------------------------------------------------------------ 输出字段


def zlib_search_url(title: str) -> str:
    """每日书单点开即打开的 Z-Library 搜索地址。"""
    return catalog.zlib_url(title)


def _url_with(title: str, base: str) -> str:
    """用已解析好的入口拼搜索地址（批量生成时只解析一次入口）。"""
    return f"{base}/s/{urllib.parse.quote(title, safe='')}?"


def buy_links(item: dict, base: str | None = None) -> list[dict]:
    """正规购买 / 搜索入口（Z-Library 之外的参考链接）。"""
    query = urllib.parse.quote(item["title"])
    zlib = _url_with(item["title"], base) if base else zlib_search_url(item["title"])
    links = [{"name": "Z-Library", "url": zlib}]
    if item.get("url"):
        links.append({"name": "豆瓣", "url": item["url"]})
    else:
        links.append({"name": "豆瓣搜",
                      "url": f"https://search.douban.com/book/subject_search?search_text={query}"})
    links.extend([
        {"name": "京东搜", "url": f"https://search.jd.com/Search?keyword={query}"},
        {"name": "当当搜", "url": f"https://search.dangdang.com/?key={query}"},
        {"name": "多抓鱼", "url": f"https://www.duozhuayu.com/search/book/{query}"},
    ])
    return links


def meta_line(item: dict) -> str:
    """作者 / 出版信息一行摘要。"""
    return clean_author(item.get("author")) or clean_text(item.get("abstract") or "")


def fallback_why(item: dict) -> str:
    """没启用大模型（或调用失败）时的模板推荐理由。"""
    title = item.get("title", "")
    category = item.get("category", "其他")
    if item.get("source") == "douban" and item.get("rating"):
        return (f"豆瓣 {item['rating']:.1f} 分、{int(item.get('votes') or 0)} 人评价，"
                f"属于{category}方向的口碑新书。")
    if item.get("source") == "zhot":
        return f"Z-Library 中文热门搜索里靠前的{category}，适合作为近期备选。"
    return f"按你的书库口味挑出的{category}新书《{title}》，和已收藏的方向最接近。"


# ------------------------------------------------------------------ 推荐理由（LLM）


def enrich_why(books: list[dict], use_llm: bool = False) -> list[dict]:
    """给每本书补 `why` 模板文案（**本地、亚毫秒级、不发网络**）。

    大模型推荐语是可选增强，**默认不在热路径里调用**：启用大模型时由
    `schedule_llm_reasons()` 在后台线程生成并写回，失败静默保留模板。
    需要同步强一致（测试/脚本）时传 `use_llm=True`。
    """
    for book in books:
        book.setdefault("why_source", "template")
        book["why"] = ""
    if not books:
        return books

    if use_llm:
        try:
            settings = config.load_settings()
        except Exception:
            settings = {}
        if settings.get("llm_enabled"):
            try:
                from .llm import active_provider, chat

                if active_provider() is None:
                    raise RuntimeError("没有可用的大模型 provider")
                reasons = _llm_reasons(books, chat)
                for book in books:
                    text = reasons.get(core_key(book["title"]))
                    if text:
                        book["why"] = text
                        book["why_source"] = "llm"
            except Exception as exc:  # noqa: BLE001 - LLM 不可用不能让书单失败
                log.warning("推荐理由改用模板文案：%s: %s", type(exc).__name__, exc)

    for book in books:
        if not book.get("why"):
            book["why"] = fallback_why(book)
    return books


_LLM_INFLIGHT: set[str] = set()
_LLM_LOCK = threading.Lock()
_BOOKLIST_LOCK = threading.RLock()


def schedule_llm_reasons(day: str | None = None) -> bool:
    """后台线程生成大模型推荐语并写回当天书单；立刻返回，不阻塞响应。

    只有启用大模型时才启动。同一天同时只跑一个任务；生成期间用户换了书单/点了反馈，
    写回时会重新读取最新书单，只更新仍存在的书，不会覆盖用户改动。
    """
    try:
        if not config.load_settings().get("llm_enabled"):
            return False
    except Exception:
        return False
    key = day or _today()
    with _LLM_LOCK:
        if key in _LLM_INFLIGHT:
            return False
        _LLM_INFLIGHT.add(key)

    def work() -> None:
        try:
            from .llm import active_provider, chat

            if active_provider() is None:
                return
            data = get_booklist(key)
            if not data or not data.get("books"):
                return
            targets = [b for b in data["books"] if b.get("why_source") != "llm"]
            if not targets:
                return
            reasons = _llm_reasons(targets, chat)
            if not reasons:
                return
            with _BOOKLIST_LOCK:
                fresh = get_booklist(key)
                if not fresh:
                    return
                changed = False
                for book in fresh.get("books") or []:
                    text = reasons.get(core_key(str(book.get("title") or "")))
                    if text and book.get("why") != text:
                        book["why"] = text
                        book["why_source"] = "llm"
                        changed = True
                if changed:
                    save_booklist(key, fresh["books"], fresh.get("pool"))
        except Exception as exc:  # noqa: BLE001 - 后台增强失败不影响书单
            log.warning("后台大模型推荐语失败（保留模板文案）：%s: %s",
                        type(exc).__name__, exc)
        finally:
            with _LLM_LOCK:
                _LLM_INFLIGHT.discard(key)

    threading.Thread(target=work, name=f"llm-why-{key}", daemon=True).start()
    return True


def _llm_reasons(books: list[dict], chat: Callable[..., str]) -> dict[str, str]:
    """一次调用批量生成每本书的一句话理由，按书名对齐返回。"""
    listing = "\n".join(
        f"{idx}. 《{book['title']}》｜{book.get('author') or '作者未知'}｜{book.get('category')}"
        f"｜{book.get('source_label')}"
        for idx, book in enumerate(books, 1)
    )
    messages = [
        {"role": "system", "content": "你是中文图书编辑，推荐语简洁、具体、不夸张，不使用感叹号。"},
        {"role": "user", "content": (
            "下面是今天的候选书单。请为每一本写一句话推荐理由（20~40 个汉字），"
            "说明它适合什么样的读者或阅读场景。严格按「序号. 理由」的格式逐行输出，"
            "不要重复书名，不要编造评分、销量或奖项。\n\n" + listing
        )},
    ]
    reply = chat(messages, temperature=0.7)
    reasons: dict[str, str] = {}
    for line in str(reply or "").splitlines():
        match = re.match(r"^\s*(\d{1,2})\s*[.、．)]\s*(.+?)\s*$", unescape(line))
        if not match:
            continue
        index = int(match.group(1))
        text = match.group(2).strip().strip("「」\"'“”")
        if 1 <= index <= len(books) and text:
            reasons[core_key(books[index - 1]["title"])] = text[:120]
    if not reasons:
        raise RuntimeError("大模型返回内容无法解析")
    return reasons


# ------------------------------------------------------------------ 主流程


def _to_book(item: dict, base: str | None = None) -> dict:
    """内部候选 -> 契约里的 Book。"""
    title = item.get("title", "")
    return {
        "title": title,
        "author": clean_author(item.get("author")),
        "source": item.get("source", ""),
        "source_label": item.get("source_label", ""),
        "category": item.get("category", "其他"),
        "family": item.get("family", "other"),
        "tags": item.get("tags") or [],
        "key": item.get("key", ""),
        "taste": item.get("taste"),
        "rating": round(float(item.get("rating") or 0), 1),
        # 豆瓣是 10 分制，Z-Library / Z-Recommend / 热门搜索是 5 分制。
        # 不标出来的话，下游没法正确归一。
        "rating_scale": 10 if item.get("source") == "douban" else 5,
        # 多来源加权综合分（0~10）。Z-Library 5 分制、豆瓣 10 分制混在一起没法比，
        # 综合分才是可比的口径；没有评分来源时为 0.0。
        "composite": round(float(item.get("composite") or 0), 2),
        "votes": int(item.get("votes") or 0),
        "note": item.get("note", ""),
        "why": item.get("why", ""),
        "zlib_url": _url_with(title, base) if base else zlib_search_url(title),
        "buy_links": buy_links(item, base),
        "meta": meta_line(item),
    }


POOL_FACTOR = 3          # 候选池 = 需要本数 × 3，供「换一批」和「踩完补位」使用
TASTE_WEIGHT = 0.8       # 口味分在最终排序里的影响力
# 综合分作为加分项：`score * (1 + COMPOSITE_BONUS * composite/10)`。
# 权重别太大，否则高分的书会把「换一批」锁死；0.3 是温和的抬升。
COMPOSITE_BONUS = 0.3


def _annotate(items: list[dict], taste: dict, prior: dict, seed: str) -> list[dict]:
    """给候选打多维标签，并按口味模型重新算分。

    最终分 = 原分 × (0.5 + taste)。taste 是 0~1 的 Thompson 采样值，
    所以 0.5 相当于不改变原分；喜欢的标签会把书往上顶，不喜欢的往下压，
    而且每次采样结果不同，「换一批」才能真换出新东西。
    """
    rng = random.Random(seed)
    for item in items:
        tag_list = tags_svc.tag_book(
            str(item.get("title") or ""),
            str(item.get("author") or ""),
            str(item.get("category") or ""),
        )
        item["tags"] = [{"dim": d, "tag": t, "w": w} for d, t, w in tag_list]
        sampled = taste_svc.score_tags(tag_list, taste, prior, rng)
        item["taste"] = round(sampled, 3)
        base = float(item.get("score") or 0)
        item["base_score"] = round(base, 3)
        # 综合分是加分项：`score * (1 + 0.3 * composite/10)`。
        # 不加太大权重，只让多来源都高分的书稳定排在前面，不压制探索。
        composite = float(item.get("composite") or 0)
        item["score"] = round(
            base * (0.5 + TASTE_WEIGHT * sampled) * (1.0 + COMPOSITE_BONUS * composite / 10.0),
            3,
        )
    return items


def _library_prior(library: list[dict]) -> dict[str, float]:
    return taste_svc.library_prior(library, tags_svc.tag_book)


def _candidate_ratings(item: dict, douban_pool: list[dict] | None = None) -> list[dict]:
    """从候选自带的评分 + 本地豆瓣池构造评分列表（用于综合分）。

    评分列表与 `services.ratings` 输出的格式一致（每项含 `source` 和 0~10 的 `score`）。
    只读本地数据、绝不发网络请求；查不到就返回空列表，由 `composite_score` 兜底为 0.0。
    """
    ratings: list[dict] = []
    rating = float(item.get("rating") or 0)
    source = str(item.get("source") or "")
    if rating > 0:
        if source == "douban":
            ratings.append({"source": "douban", "score": round(min(rating, 10.0), 2)})
        else:
            # Z-Library 系列（zrec / zhot / zsearch）是 5 分制，归一到 0~10
            ratings.append({"source": "zlib", "score": round(min(rating / 5.0 * 10.0, 10.0), 2)})
    if source != "douban":
        key = item.get("key")
        if key:
            for d in douban_pool or []:
                if core_key(str(d.get("title") or "")) == key:
                    dr = float(d.get("rating") or 0)
                    if dr > 0:
                        ratings.append({"source": "douban", "score": round(min(dr, 10.0), 2)})
                    break
    return ratings


def build_with_pool(count: int = 10,
                    allow_network: bool = False,
                    avoid_keys: set[str] | None = None) -> tuple[list[dict], list[dict]]:
    """返回 (今日书单, 候选池)。

    候选池是「比书单多好几倍」的已打分候选，用来支撑：
    - 点「不感兴趣」后自动补一本上来
    - 点「换一批」直接换一批不同的

    **默认完全离线**（`allow_network=False`）：只读本地书库/快照/豆瓣缓存/搜索缓存，
    不发任何网络请求。`allow_network=True` 仅用于显式预热/测试。
    """
    want = max(COUNT_MIN, min(COUNT_MAX, int(count or COUNT_MIN)))
    day = _today()
    snap = catalog.snapshot()
    library = catalog.library_rows()
    downloads = catalog.download_rows()

    owned = owned_keys(library, downloads)
    excluded = set(feedback.disliked_keys()) | set(avoid_keys or ())
    preferred = preferred_families()
    bias = feedback.family_bias()
    # 明确偏好的方向不受历史少量误点降权影响
    for fam in preferred:
        bias[fam] = max(float(bias.get(fam, 1.0) or 1.0), 1.0)
    weights = family_weights(bias, preferred)

    zrec, zhot = build_online_candidates(
        library,
        snap.get("zrecommend") or [],
        snap.get("zlib_hot_queries") or {},
        downloads,
        owned,
        excluded=excluded,
    )
    personalized: list[dict] = [*zhot, *zrec]

    # 探索机制：给一部分坑位留作「非主力方向」，避免书单被男频网文占满。
    explore = float(config.load_settings().get("explore_ratio", 0.2) or 0.0)
    quota = allocate_family_quota(want, weights, bias, explore=explore)
    supplied = Counter(item.get("family") or "other" for item in personalized)
    gaps = sorted(
        (family for family, need in quota.items() if supplied[family] < need),
        key=lambda family: -(quota[family] - supplied[family]),
    )
    if gaps:
        wanted = list(gaps)
        for fam in preferred:
            if fam not in wanted:
                wanted.insert(0, fam)
        keywords = search_keywords(
            [str(row.get("title") or "") for row in library],
            liked_authors=feedback.liked_authors(),
            wanted_families=wanted,
        )
        # 明确偏好（男频网文）的搜索词优先排满：无限流/玄幻/都市/重生/系统流/高武/仙侠…
        focus = [word for fam in preferred for word in SEARCH_GENRES.get(fam, ())]
        keywords = list(dict.fromkeys([*focus, *keywords]))
        extra = build_search_candidates(
            keywords, owned, excluded=excluded,
            known_keys={item["key"] for item in personalized}, day=day,
            allow_network=allow_network,
        )
        if extra:
            personalized.extend(extra)

    douban_pool = load_douban_pool()
    douban = build_douban_candidates(
        douban_pool, owned, datetime.now().year, excluded=excluded
    )

    # 综合分：在打分前先按本地数据算出，作为排序加分项。
    for item in personalized:
        item["composite"] = taste_svc.composite_score(_candidate_ratings(item, douban_pool))
    for item in douban:
        item["composite"] = taste_svc.composite_score(_candidate_ratings(item, douban_pool))

    # 口味建模：标签 + Thompson 采样打分
    taste = taste_svc.load_taste()
    prior = _library_prior(library)
    _annotate(personalized, taste, prior, seed=f"{day}|p")
    _annotate(douban, taste, prior, seed=f"{day}|d")

    history_data = load_history(day)
    chosen = choose_books(personalized, douban, history_data, day, want, weights, bias)

    # 候选池：所有候选按最终分排序，书单里的书排除在外
    chosen_keys = {item["key"] for item in chosen}
    pool_source = sorted([*personalized, *douban],
                         key=lambda x: -float(x.get("score") or 0))
    pool = [item for item in pool_source if item["key"] not in chosen_keys]

    base = catalog.zlib_base()
    return [_to_book(i, base) for i in chosen], [_to_book(i, base) for i in pool[:want * POOL_FACTOR]]


def build_candidates(count: int = 10) -> list[dict]:
    """跑一遍完整候选流程，返回选定书目（未落库）。"""
    books, _pool = build_with_pool(count)
    if len(books) < max(COUNT_MIN, int(count or COUNT_MIN)):
        log.warning("候选不足：想要 %d 本，实际选出 %d 本", count, len(books))
    return books


def generate(count: int | None = None, avoid_current: bool = False) -> dict:
    """生成并保存当天的书单。

    `count` 为 None 时用 `settings.book_count`。返回
    `{"day": "YYYY-MM-DD", "count": n, "books": [Book]}`。
    `avoid_current=True` 时避开当天当前书单里的书（用于「刷新推荐」换一批）。
    """
    started = time.perf_counter()
    if count is None:
        count = int(config.load_settings().get("book_count") or 10)
    want = max(COUNT_MIN, min(COUNT_MAX, int(count)))
    avoid: set[str] | None = None
    if avoid_current:
        current = get_booklist(_today()) or {}
        avoid = {
            str(b.get("key") or core_key(str(b.get("title") or "")))
            for b in (current.get("books") or []) if isinstance(b, dict)
        }
        avoid.discard("")
    # 热路径 100% 本地：书库/快照/豆瓣缓存/搜索缓存 + 口味采样，纯 CPU 计算。
    books, pool = build_with_pool(want, allow_network=False, avoid_keys=avoid)
    books = enrich_why(books)
    # 多源评分：只用本地已有数据（豆瓣池 / Z-Library / 豆瓣缓存），不发外网请求。
    try:
        from . import ratings as ratings_svc

        ratings_svc.attach_many(books, allow_remote=False)
    except Exception as exc:  # noqa: BLE001 - 评分是增强，失败不影响书单
        log.warning("多源评分失败：%s: %s", type(exc).__name__, exc)
    for book in books:
        try:
            book["composite"] = taste_svc.composite_score(book.get("ratings") or [])
        except Exception:
            pass
    day = _today()
    save_booklist(day, books, pool)
    # 大模型推荐语放后台：用户立刻看到书单，几秒后文案自动替换。
    try:
        schedule_llm_reasons(day)
    except Exception as exc:  # noqa: BLE001
        log.warning("后台推荐语调度失败：%s: %s", type(exc).__name__, exc)
    # 豆瓣简介 + 高赞短评同样后台补齐（书单先秒出，页面刷新即可看到内容）。
    try:
        from . import book_content

        book_content.schedule_enrichment(day)
    except Exception as exc:  # noqa: BLE001
        log.warning("后台简介/短评调度失败：%s: %s", type(exc).__name__, exc)
    log.info("书单生成完成：%d 本，耗时 %.1f ms", len(books),
             (time.perf_counter() - started) * 1000)
    return {"day": day, "count": len(books), "books": books}


def save_booklist(day: str, books: list[dict], pool: list[dict] | None = None) -> None:
    """把当天书单（和候选池）写进 booklists 表；同一天重跑就覆盖。"""
    init_db()
    payload = json.dumps(
        {"day": day, "count": len(books), "books": books, "pool": pool or []},
        ensure_ascii=False,
    )
    with connect() as conn:
        conn.execute(
            "INSERT INTO booklists(day, count, payload, created_at) VALUES(?, ?, ?, ?) "
            "ON CONFLICT(day) DO UPDATE SET count = excluded.count, "
            "payload = excluded.payload, created_at = excluded.created_at",
            (day, len(books), payload, time.time()),
        )


def get_booklist(day: str) -> dict | None:
    """读某天的书单；没有就返回 None。"""
    init_db()
    with connect() as conn:
        row = conn.execute("SELECT day, payload FROM booklists WHERE day = ?", (day,)).fetchone()
    if row is None:
        return None
    try:
        data = json.loads(row["payload"])
    except json.JSONDecodeError:
        return None
    if not isinstance(data, dict) or not isinstance(data.get("books"), list):
        return None
    data["day"] = str(row["day"])
    data["count"] = len(data["books"])
    return data


def today_booklist(count: int | None = None) -> dict:
    """取当天书单。

    当天已有书单且本数够就直接返回缓存；**缓存本数少于设置值时**，从候选池
    补足到目标数（纯本地操作，不发网络请求，要快）。生成一次要抓豆瓣 + 定向
    搜索，可能要几十秒，所以绝不因为本数设置变了就同步重算；想按新本数重算
    请调 `generate()`（前台「重新生成」按钮走这个）。
    """
    want = count
    if want is None:
        want = int(config.load_settings().get("book_count") or 10)
    want = max(COUNT_MIN, min(COUNT_MAX, int(want)))
    day = _today()
    cached = get_booklist(day)
    if not cached or not cached.get("books"):
        return generate(want)

    books = list(cached.get("books") or [])
    if len(books) >= want:
        return cached

    # 缓存本数少于目标：从候选池按顺序补足，纯本地、不重算。
    pool = list(cached.get("pool") or [])
    used = {b.get("key") for b in books}
    added: list[dict] = []
    for candidate in pool:
        if len(books) + len(added) >= want:
            break
        key = candidate.get("key")
        if not key or key in used:
            continue
        used.add(key)
        added.append(candidate)
    if added:
        added = enrich_why(added)
        books = books + added
    cached["books"] = books
    cached["count"] = len(books)
    save_booklist(day, books, pool)
    if added:
        # 从候选池补进来的书也要补豆瓣简介/高赞短评（后台，不阻塞本次响应）
        try:
            from . import book_content

            book_content.schedule_enrichment(day)
        except Exception as exc:  # noqa: BLE001
            log.warning("补位后简介调度失败：%s: %s", type(exc).__name__, exc)
    return cached


def refresh(count: int | None = None) -> dict:
    """刷新推荐：重新算一批，**避开当前书单里的所有书**，并尽量换满 count 本。

    与 generate 不同：generate 同日重跑通常仍得到高度重合的结果；
    refresh 把当前书单的 key 临时加入排除集，优先换新书；候选不够时
    才用当前书单里仍然合规（未下载/未踩/未喜欢过）的书兜底，数量不够
    时不硬凑。返回新书单并落库，页面点「刷新推荐」或「换一批」都走这里。
    """
    day = _today()
    if count is None:
        count = int(config.load_settings().get("book_count") or 10)
    want = max(COUNT_MIN, min(COUNT_MAX, int(count)))
    # 必须在 generate 覆盖当天书单之前记下旧书单，否则候选不足时兜底拿的是
    # generate 刚生成的新书，会把 30 本缩成个位数。
    previous = get_booklist(day) or {}
    old_books = list(previous.get("books") or [])
    previous_pool = list(previous.get("pool") or [])
    result = generate(want, avoid_current=True)
    books = list(result.get("books") or [])
    if len(books) < want:
        old = old_books
        owned = owned_keys(catalog.library_rows(), catalog.download_rows())
        disliked = feedback.disliked_keys()
        preferred = preferred_families()
        seen = {str(b.get("key") or core_key(str(b.get("title") or ""))) for b in books}
        extras: list[dict] = []
        # 候选不足时兜底也先保留偏好方向（男频网文），别把换来的新书都变成非偏好类
        old_sorted = sorted(old, key=lambda b: 0 if b.get("family") in preferred else 1)
        for book in old_sorted:
            if len(books) + len(extras) >= want:
                break
            title = str(book.get("title") or "")
            key = str(book.get("key") or core_key(title))
            if not key or key in seen or key in disliked:
                continue
            # 已下载/已踩的书即便在当前旧书单里也绝不再塞回来
            if is_owned(title, owned):
                continue
            seen.add(key)
            extras.append(book)
        if extras:
            books.extend(enrich_why(extras))
            if preferred:
                books.sort(key=lambda b: 0 if b.get("family") in preferred else 1)
            stored = get_booklist(day) or {}
            # 池子合并新生成候选与旧池，避免多次刷新后候选越换越少
            merged_pool = list(stored.get("pool") or result.get("pool") or [])
            seen_pool = {str(x.get("key") or "") for x in merged_pool}
            for cand in previous_pool:
                ck = str(cand.get("key") or "")
                if ck and ck not in seen_pool:
                    seen_pool.add(ck)
                    merged_pool.append(cand)
            save_booklist(day, books, merged_pool)
    result["books"] = books
    result["count"] = len(books)
    result["day"] = day
    return result


def reshuffle(count: int | None = None) -> dict:
    """换一批（兼容旧接口）：等价于 refresh——换掉当前书单里的书。"""
    return refresh(count)


def refill(day: str | None = None, only_remove: bool = False) -> dict:
    """把书单里被点「不感兴趣」的书清掉，可选从候选池补回来。

    `only_remove=True` 时只剔除不补（对应「关掉自动补位」的设置）：
    书单会变少，等用户手动点「换一批」。
    """
    day = day or _today()
    data = get_booklist(day)
    if not data:
        return generate(None)

    pool: list[dict] = data.get("pool") or []
    disliked = feedback.disliked_keys()
    books = [b for b in (data.get("books") or []) if b.get("key") not in disliked]
    want = max(COUNT_MIN, min(COUNT_MAX, int(data.get("count") or len(books) or 10)))

    if only_remove or len(books) >= want or not pool:
        save_booklist(day, books, pool)
        return {"day": day, "count": len(books), "books": books}

    used = {b.get("key") for b in books}
    added: list[dict] = []
    for candidate in pool:
        if len(books) + len(added) >= want:
            break
        key = candidate.get("key")
        if not key or key in used or key in disliked:
            continue
        used.add(key)
        added.append(candidate)

    if added:
        added = enrich_why(added)
        books = books + added
    save_booklist(day, books, pool)
    return {"day": day, "count": len(books), "books": books, "refilled": len(added)}


def history(limit: int = 14) -> list[dict]:
    """最近 N 天的书单（新的在前）。"""
    limit = max(1, min(120, int(limit or 14)))
    init_db()
    with connect() as conn:
        rows = conn.execute(
            "SELECT day, payload FROM booklists ORDER BY day DESC LIMIT ?", (limit,)
        ).fetchall()
    out: list[dict] = []
    for row in rows:
        try:
            data = json.loads(row["payload"])
        except json.JSONDecodeError:
            continue
        if not isinstance(data, dict):
            continue
        books = data.get("books") if isinstance(data.get("books"), list) else []
        out.append({"day": str(row["day"]), "count": len(books), "books": books})
    return out

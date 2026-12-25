"""口味模型：多维标签上的 Thompson Sampling。

为什么用这个
------------
场景是「单用户 + 即时赞踩 + 需要不停补位」：
- 没有多用户协同数据，协同过滤（LightFM / 矩阵分解）用不上；
- 纯规则排序不会从反馈里学习；
- 上下文老虎机（LinUCB）能学，但要求特征向量维度固定、要解矩阵，调参重。

每个标签独立维护一个 Beta(α, β) 分布最贴合这里：α 是「喜欢这个标签的次数」，
β 是「不喜欢的次数」。打分时从分布里采样，所以：
- 赞过的标签期望值高，踩过的低 → 越用越准；
- 没见过的标签方差大，偶尔会被采样成高分 → 天然带探索，能补位；
- 每次采样结果不同 → 点「换一批」能真换出一批不一样的。

数据结构
--------
`tag_taste` 表：一行一个标签键（形如 `genre:玄幻`），存 α 和 β。
没有行的标签按全局先验 (1, 1) 处理。
"""
from __future__ import annotations

import random
import time
from collections import defaultdict

from ..db import connect

# 先验：α0 = 1 + PRIOR_STRENGTH * 该标签在书库里的占比
# 让"你收藏里本来就多的方向"有个更高的起点，而不是所有标签都从 0.5 开始
PRIOR_STRENGTH = 2.0
BASE_ALPHA = 1.0
BASE_BETA = 1.0

# 反馈强度：赞 +1.0，踩 -1.6（踩更伤，因为用户的负反馈更明确）
LIKE_WEIGHT = 1.0
DISLIKE_WEIGHT = 1.6

# 时间衰减：反馈超过这么久（天）开始降权，避免早期偏好永久压制新口味
DECAY_DAYS = 90.0

# 综合分权重：豆瓣 0.6、起点 0.3、QQ阅读 0.25、Z-Library 0.15。
# 只对「有分」的来源加权，没有分就不参与，避免缺数据把分数拉低。
COMPOSITE_WEIGHTS: dict[str, float] = {
    "douban": 0.6,
    "qidian": 0.3,
    "qq": 0.25,
    "zlib": 0.15,
}


def _row_key(tag_key: str) -> str:
    return tag_key


def load_taste() -> dict[str, tuple[float, float]]:
    """读出所有标签的 (α, β)。"""
    with connect() as conn:
        rows = conn.execute("SELECT tag_key, alpha, beta FROM tag_taste").fetchall()
    return {r["tag_key"]: (float(r["alpha"]), float(r["beta"])) for r in rows}


def prior_for(tag_key: str, prior: dict[str, float] | None = None) -> tuple[float, float]:
    """标签的先验 (α, β)。

    `prior` 是「该标签在书库里的占比」，用来抬高你本来就爱看的方向的起点。
    """
    share = float((prior or {}).get(tag_key, 0.0))
    return BASE_ALPHA + PRIOR_STRENGTH * share, BASE_BETA


def score_tags(tags: list[tuple[str, str, float]],
               taste: dict[str, tuple[float, float]] | None = None,
               prior: dict[str, float] | None = None,
               rng: random.Random | None = None) -> float:
    """对一本书的多维标签做 Thompson 采样打分，返回 0~1。

    每个标签从 Beta(α, β) 采一个值，再按标签权重加权平均。
    同一本书每次调用结果可能不同，这就是探索的来源。
    """
    if not tags:
        return 0.5
    taste = taste if taste is not None else load_taste()
    rng = rng or random
    total_weight = 0.0
    acc = 0.0
    for dimension, tag, weight in tags:
        key = f"{dimension}:{tag}"
        alpha, beta = taste.get(key) or prior_for(key, prior)
        sampled = rng.betavariate(max(alpha, 0.01), max(beta, 0.01))
        acc += sampled * weight
        total_weight += weight
    return acc / total_weight if total_weight else 0.5


def expected_tags(tags: list[tuple[str, str, float]],
                  taste: dict[str, tuple[float, float]] | None = None,
                  prior: dict[str, float] | None = None) -> float:
    """不做采样，返回期望值（用于展示、调试和稳定排序）。"""
    if not tags:
        return 0.5
    taste = taste if taste is not None else load_taste()
    total_weight = 0.0
    acc = 0.0
    for dimension, tag, weight in tags:
        key = f"{dimension}:{tag}"
        alpha, beta = taste.get(key) or prior_for(key, prior)
        acc += (alpha / (alpha + beta)) * weight
        total_weight += weight
    return acc / total_weight if total_weight else 0.5


def update(tags: list[tuple[str, str, float]], liked: bool) -> int:
    """按一本书的标签更新口味。赞加 α，踩加 β，返回更新了几个标签。"""
    if not tags:
        return 0
    weight = LIKE_WEIGHT if liked else DISLIKE_WEIGHT
    now = time.time()
    updated = 0
    with connect() as conn:
        for dimension, tag, tag_weight in tags:
            key = f"{dimension}:{tag}"
            # 标签权重参与更新强度：主标签（1.0）比次标签（0.6）影响更大
            delta = weight * float(tag_weight)
            alpha_delta = delta if liked else 0.0
            beta_delta = 0.0 if liked else delta
            conn.execute(
                "INSERT INTO tag_taste(tag_key, alpha, beta, updated_at) VALUES(?,?,?,?) "
                "ON CONFLICT(tag_key) DO UPDATE SET "
                "alpha = alpha + excluded.alpha - 1, "
                "beta = beta + excluded.beta - 1, "
                "updated_at = excluded.updated_at",
                (key, BASE_ALPHA + alpha_delta, BASE_BETA + beta_delta, now),
            )
            updated += 1
    return updated


def bias(taste: dict[str, tuple[float, float]] | None = None,
         min_samples: float = 0.3) -> dict[str, float]:
    """每个标签相对先验的偏好程度（>1 喜欢，<1 不喜欢），用于后台展示。"""
    taste = taste if taste is not None else load_taste()
    out: dict[str, float] = {}
    for key, (alpha, beta) in taste.items():
        observed = (alpha - BASE_ALPHA) + (beta - BASE_BETA)
        if observed < min_samples:
            continue
        out[key] = alpha / (alpha + beta)
    return dict(sorted(out.items(), key=lambda kv: -abs(kv[1] - 0.5)))


def library_prior(rows: list[dict], tagger) -> dict[str, float]:
    """用书库算每个标签的占比，作为口味先验。"""
    counts: dict[str, float] = defaultdict(float)
    total = 0
    for row in rows:
        title = str(row.get("title") or "")
        if not title:
            continue
        total += 1
        for dimension, tag, _ in tagger(title, str(row.get("author") or ""),
                                        str(row.get("category") or "")):
            counts[f"{dimension}:{tag}"] += 1.0
    if not total:
        return {}
    return {key: value / total for key, value in counts.items()}


def reset_taste() -> None:
    """清空口味学习结果（后台「重置口味」用）。"""
    with connect() as conn:
        conn.execute("DELETE FROM tag_taste")


def decay(days: float = DECAY_DAYS) -> None:
    """把久未更新的反馈往先验方向收缩，避免早期偏好永久主导。"""
    cutoff = time.time() - days * 86400
    with connect() as conn:
        conn.execute(
            "UPDATE tag_taste SET "
            "alpha = ? + (alpha - ?) * 0.5, "
            "beta = ? + (beta - ?) * 0.5, "
            "updated_at = ? WHERE updated_at < ?",
            (BASE_ALPHA, BASE_ALPHA, BASE_BETA, BASE_BETA, time.time(), cutoff),
        )


def composite_score(ratings: list[dict]) -> float:
    """把多来源评分加权混合成 0~10 的综合分。

    权重：豆瓣 0.6、起点 0.3、QQ阅读 0.25、Z-Library 0.15。
    只对 score>0 的来源加权；没有可用来源返回 0.0。

    `ratings` 的每一项形如 `{"source": "douban"|"qidian"|"qq"|"zlib", "score": 0~10}`，
    与 `services.ratings` 输出的评分列表同构。权重只对已有分生效，
    缺的来源直接忽略（而不是按 0 分参与），否则一本没上豆瓣的书会被压到很低。
    """
    total = 0.0
    weight_sum = 0.0
    for item in ratings or []:
        try:
            score = float(item.get("score") or 0)
        except (TypeError, ValueError):
            continue
        if score <= 0:
            continue
        weight = COMPOSITE_WEIGHTS.get(str(item.get("source") or ""), 0.0)
        if weight <= 0:
            continue
        total += score * weight
        weight_sum += weight
    if weight_sum <= 0:
        return 0.0
    return round(total / weight_sum, 2)

"""用户口味反馈：喜欢 / 不感兴趣。

这是解决「推荐越来越不对味」的长期机制。用户对某本书点一下，就直接影响
下一次选书：

- `dislike`：这本书永远不再出现，并给它所属 family 降权
- `like`：给它所属 family 加权，同作者的书也会被优先
- family 偏置是乘数，范围 [0.5, 1.8]，不会因为几条反馈就把某个方向彻底打死

推荐模块只需调用 `family_bias()` 和 `disliked_keys()`。
"""
from __future__ import annotations

import time

from ..db import connect

VALID_VERDICTS = {"like", "dislike"}
BIAS_MIN = 0.5
BIAS_MAX = 1.8


def set_feedback(title: str, verdict: str, family: str = "", title_key: str = "") -> dict:
    """记录/更新一条反馈（同一本书只保留一条）。"""
    from .taxonomy import core_key

    if verdict not in VALID_VERDICTS:
        raise ValueError(f"verdict 只能是 {sorted(VALID_VERDICTS)}")
    key = title_key or core_key(title)
    if not key:
        raise ValueError("书名不能为空")
    with connect() as conn:
        conn.execute(
            "INSERT INTO feedback(title_key, title, verdict, family, created_at) "
            "VALUES(?,?,?,?,?) ON CONFLICT(title_key) DO UPDATE SET "
            "verdict = excluded.verdict, family = excluded.family, "
            "created_at = excluded.created_at",
            (key, title, verdict, family, time.time()),
        )
    return {"ok": True, "title_key": key, "verdict": verdict}


def remove_feedback(title_key: str) -> dict:
    with connect() as conn:
        conn.execute("DELETE FROM feedback WHERE title_key = ?", (title_key,))
    return {"ok": True}


def list_feedback() -> list[dict]:
    with connect() as conn:
        rows = [dict(r) for r in conn.execute(
            "SELECT title_key, title, verdict, family, created_at "
            "FROM feedback ORDER BY created_at DESC").fetchall()]
    return rows


def disliked_keys() -> set[str]:
    """永远不该再被推荐的书。"""
    with connect() as conn:
        rows = conn.execute("SELECT title_key FROM feedback WHERE verdict = 'dislike'").fetchall()
    return {r["title_key"] for r in rows}


def family_bias() -> dict[str, float]:
    """按反馈计算每个 family 的权重乘数。

    每多一条 like 乘 1.15，每多一条 dislike 乘 0.8，最后夹在 [0.5, 1.8]。
    没有任何反馈的 family 返回空字典（调用方按 1.0 处理）。
    """
    with connect() as conn:
        rows = conn.execute(
            "SELECT family, verdict, COUNT(*) AS n FROM feedback "
            "WHERE family != '' GROUP BY family, verdict").fetchall()
    bias: dict[str, float] = {}
    for row in rows:
        family = row["family"]
        factor = 1.15 ** row["n"] if row["verdict"] == "like" else 0.8 ** row["n"]
        bias[family] = bias.get(family, 1.0) * factor
    return {k: max(BIAS_MIN, min(BIAS_MAX, v)) for k, v in bias.items()}


def liked_authors() -> set[str]:
    """点过喜欢的书的作者，用于定向搜索补充候选。"""
    with connect() as conn:
        rows = conn.execute(
            "SELECT title FROM feedback WHERE verdict = 'like'").fetchall()
    titles = [r["title"] for r in rows if r["title"]]
    if not titles:
        return set()
    placeholders = ",".join("?" * len(titles))
    with connect() as conn:
        rows = conn.execute(
            f"SELECT author FROM catalog_books WHERE title IN ({placeholders})",
            titles,
        ).fetchall()
    return {r["author"] for r in rows if r["author"]}

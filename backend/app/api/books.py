"""书单接口：今日书单、重新生成、历史。"""
from __future__ import annotations

from fastapi import APIRouter, Depends, Query

from .. import config
from ..schemas import BookRefreshPayload
from ..services import recommender
from .deps import require_session

router = APIRouter(prefix="/api/books", tags=["books"], dependencies=[Depends(require_session)])


@router.get("/today")
def today(count: int | None = Query(default=None, ge=1, le=50)) -> dict:
    """今日书单；`?count=` 可临时覆盖设置里的本数。当天已有记录直接复用。"""
    data = recommender.today_booklist(count)
    return {"ok": True, "day": data["day"], "count": data["count"], "books": data["books"]}


@router.post("/refresh")
def refresh(payload: BookRefreshPayload | None = None) -> dict:
    """重新计算并落库今日书单；不传 count 时沿用设置值。"""
    count = payload.count if payload else None
    if count is None:
        count = int(config.load_settings().get("book_count") or 10)
    data = recommender.generate(count)
    return {"ok": True, "day": data["day"], "count": data["count"], "books": data["books"]}


@router.post("/reshuffle")
def reshuffle(payload: BookRefreshPayload | None = None) -> dict:
    """换一批：从候选池里换一组没出现过的书（已点赞的会保留）。"""
    count = payload.count if payload else None
    data = recommender.reshuffle(count)
    return {"ok": True, "day": data["day"], "count": data["count"], "books": data["books"]}


@router.get("/history")
def history(limit: int = Query(default=14, ge=1, le=120)) -> list[dict]:
    """最近若干天的书单，新的在前。"""
    return recommender.history(limit)

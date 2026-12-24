"""口味反馈接口。"""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field

from ..services import feedback as feedback_service
from ..services import recommender
from ..services import tags as tags_service
from ..services import taste as taste_service
from .deps import require_session

router = APIRouter(prefix="/api/feedback", tags=["feedback"],
                   dependencies=[Depends(require_session)])


class FeedbackPayload(BaseModel):
    title: str = Field(min_length=1, max_length=300)
    verdict: str = Field(pattern="^(like|dislike)$")
    family: str = ""
    title_key: str = ""


@router.get("")
def list_feedback() -> dict:
    return {"ok": True, "items": feedback_service.list_feedback()}


@router.post("")
def create_feedback(payload: FeedbackPayload) -> dict:
    try:
        result = feedback_service.set_feedback(
            payload.title, payload.verdict, payload.family, payload.title_key
        )
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc

    # 多维口味学习：这本书命中的每个标签都按权重加减
    tag_list = tags_service.tag_book(payload.title, category=payload.family)
    taste_service.update(tag_list, payload.verdict == "like")
    result["tags_updated"] = len(tag_list)

    # 踩掉一本就立刻补一本上来，避免书单越踩越少
    if payload.verdict == "dislike":
        try:
            result["booklist"] = recommender.refill()
        except Exception as exc:  # noqa: BLE001 - 补位失败不影响反馈本身
            result["booklist_error"] = str(exc)
    return result


@router.delete("/{title_key}")
def delete_feedback(title_key: str) -> dict:
    return feedback_service.remove_feedback(title_key)


@router.get("/bias")
def current_bias() -> dict:
    """给前端/调试看的当前权重偏置：家族级 + 多维标签级。"""
    return {
        "ok": True,
        "family_bias": feedback_service.family_bias(),
        "disliked": len(feedback_service.disliked_keys()),
        "tag_bias": taste_service.bias(),
    }


@router.post("/reset")
def reset_taste() -> dict:
    """清空多维口味学习结果。"""
    taste_service.reset_taste()
    return {"ok": True}

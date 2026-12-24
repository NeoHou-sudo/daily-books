"""口味反馈接口。"""
from __future__ import annotations

from fastapi import APIRouter, Depends, HTTPException
from pydantic import BaseModel, Field

from ..services import feedback as feedback_service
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
        return feedback_service.set_feedback(
            payload.title, payload.verdict, payload.family, payload.title_key
        )
    except ValueError as exc:
        raise HTTPException(400, str(exc)) from exc


@router.delete("/{title_key}")
def delete_feedback(title_key: str) -> dict:
    return feedback_service.remove_feedback(title_key)


@router.get("/bias")
def current_bias() -> dict:
    """给前端/调试看的当前权重偏置。"""
    return {
        "ok": True,
        "family_bias": feedback_service.family_bias(),
        "disliked": len(feedback_service.disliked_keys()),
    }
